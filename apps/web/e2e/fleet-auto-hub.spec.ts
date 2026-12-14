import { expect, test, type Page } from "@playwright/test";
import type { FakeHost } from "../src/host/fakeHost.ts";
import type { ClientFrame } from "../src/host/wire.ts";

type Fixture = {
  __goat2Fake: FakeHost;
  switchHub: (nodeId: string, generation: string, phase?: string, holdMember?: boolean) => void;
  hubSends: ClientFrame[];
};

// Feed real subscription frames to the browser client. Both peers have matching bot and thread ids.
async function linkFleet(page: Page) {
  await page.evaluate(() => {
    const fixture = window as unknown as Fixture;
    const host = fixture.__goat2Fake;
    const feeds = host as unknown as { emit(frame: unknown): void; cardSubs: Set<string>; hostStatusSubs: Set<string> };
    const send = host.send.bind(host);
    const template = host.world.threads["t-reviewer"]!;
    const bots = host.world.bots.slice(0, 4).map((bot, i) => {
      const name = ["Studio GOAT", "Code Review", "Browser Hand", "CI Watch"][i]!;
      const id = "hub-" + bot.botId;
      const text = [
        "The release is ready. All three build targets passed, and the changelog now includes the new search filters.",
        "I checked the search changes on Studio. Keyboard navigation works, and all 24 accessibility tests passed.",
        "The release preview is available for review.",
        "All three builds passed on the latest commit.",
      ][i]!;
      const card = { ...template.card, id, title: name, botId: bot.botId, status: "idle" as const, needsYou: null, latestAnswerExcerpt: text, appliedSeq: 5, children: { running: 0, total: 0 } };
      const lines = template.lines.filter((line) => ["thread.created", "input.accepted", "run.started", "item.completed", "run.finished"].includes(line.type)).map((line, j) => {
        const base = { ...line, seq: j + 1 };
        if (base.type === "thread.created") return { ...base, title: name, botId: bot.botId };
        if (base.type === "input.accepted") return { ...base, from: { kind: "user" as const }, text: i === 1 ? "How did the search review go?" : "Can we publish today's release?" };
        if (base.type === "item.completed" && base.item.type === "assistant_message") return { ...base, item: { ...base.item, threadId: id, text } };
        return base;
      });
      host.world.threads[id] = { card, lines };
      return { ...bot, sessionThreadId: id, name };
    });
    // The destination already used these ids. Import both under new ids while retaining
    // each logical identity and the same raw session ids on a different machine.
    const profiles = (nodeId: string) => bots.map((bot) => nodeId === "Laptop" ?
      { ...bot, botId: bot.botId + "-import" } : bot);
    fixture.hubSends = [];
    host.send = (frame) => {
      if (frame.type === "list_bots" || frame.type === "open_machine" || frame.type === "send_input") {
        fixture.hubSends.push(frame);
        feeds.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: frame.type === "list_bots" ? { bots: [...profiles(frame.machine!.nodeId), ...host.world.bots.slice(4)] } : {} });
      } else send(frame);
    };
    fixture.switchHub = (nodeId, generation, phase = "ready", holdMember = false) => {
      const active = profiles(nodeId);
      for (const subId of feeds.hostStatusSubs) feeds.emit({
        type: "host_status", subId, remoteBots: true, remotePanels: true, poolMain: { nodeId, botId: active[0]!.botId },
        poolOwner: { v: 1, clusterId: "fleet", nodeId, generation, rosterRevision: "1", phase,
          roster: Object.fromEntries(bots.map((bot, i) => ["origin/" + bot.botId, active[i]!.botId])) },
      });
      for (const subId of feeds.cardSubs) for (const peer of [nodeId, "third"]) for (const bot of active) {
        if (holdMember && peer === nodeId && bot.sessionThreadId === "hub-reviewer") continue;
        const card = host.world.threads[bot.sessionThreadId]!.card;
        feeds.emit({ type: "card_changed", subId, card: { ...card, botId: bot.botId, machine: { nodeId: peer, name: peer }, cardSeq: Number(generation) + 100 } });
      }
    };
    fixture.switchHub("Studio", "1");
  });
}

for (const theme of ["light", "dark"] as const) {
  test("Bot Home follows the Hub and parks the original draft in " + theme, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?fake=2R-1");
    await expect(page.getByText(/Finished reviewing opencodex/).first()).toBeVisible();
    await linkFleet(page);
    const shot = async (name: string) => {
      await expect(page.locator("[data-bot-panel-pending]")).toHaveCount(0);
      const answer = page.locator('[data-message-role="assistant"]').first();
      await expect(answer).toBeInViewport();
      await expect.poll(() => answer.evaluate((node) => {
        for (let el: Element | null = node; el; el = el.parentElement) {
          const style = getComputedStyle(el);
          if (style.visibility !== "visible" || Number(style.opacity) < 1) return false;
        }
        const bounds = node.getBoundingClientRect();
        return node.contains(document.elementFromPoint(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2));
      })).toBe(true);
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await page.screenshot({ path: test.info().outputPath(name + "-" + theme + ".png"), animations: "disabled" });
    };
    await expect.poll(() => page.evaluate(() => (window as unknown as Fixture).hubSends.some((frame) => frame.type === "list_bots" && frame.machine?.nodeId === "Studio"))).toBe(true);
    const chat = page.locator("[data-bot-chat-column]");
    await expect(chat).toContainText("all 24 accessibility tests passed");
    await shot("member");
    await expect(page.getByText("Release Notes", { exact: true })).toHaveCount(0);
    const box = chat.getByRole("textbox").first();
    await box.fill("Double-check the keyboard shortcuts.");
    await box.press("Enter");
    const sends = () => page.evaluate(() => (window as unknown as Fixture).hubSends.filter((f) => f.type === "send_input"));
    await expect.poll(sends).toMatchObject([{ threadId: "hub-reviewer", machine: { nodeId: "Studio" }, expectedPoolOwner: { nodeId: "Studio", clusterId: "fleet", generation: "1", rosterRevision: "1" }, text: "Double-check the keyboard shortcuts." }]);
    await box.fill("Unsent review notes for Studio");
    await page.evaluate(() => (window as unknown as Fixture).switchHub("Laptop", "2", "preparing", true));
    await expect(chat.getByRole("textbox")).toHaveCount(0);
    await expect.poll(() => page.evaluate(() => localStorage.getItem("goat2:composer-drafts:v1"))).toContain("Unsent review notes for Studio");
    // Laptop's member is genuinely missing. Neither Studio nor the third peer can supply it.
    await page.evaluate(() => (window as unknown as Fixture).switchHub("Laptop", "2", "ready", true));
    await expect(page.locator('[data-bot-row="reviewer-import"][data-selected="true"]')).toBeVisible();
    await expect(page.getByRole("status").filter({ hasText: "This thread cannot accept input right now." })).toBeVisible();
    await expect(chat.getByRole("textbox")).toHaveCount(0);
    await expect.poll(sends).toHaveLength(1);
    await page.evaluate(() => (window as unknown as Fixture).switchHub("Laptop", "2"));
    await expect(chat).toContainText("all 24 accessibility tests passed");
    await expect(page.locator('[data-selected="true"] [data-bot-row="reviewer-import"]')).toBeVisible();
    await expect(box).not.toContainText("Unsent review notes");
    // Studio's member has been quiet since generation 1. Only its roster refreshes on return.
    await page.evaluate(() => (window as unknown as Fixture).switchHub("Studio", "3", "ready", true));
    await expect(page.locator('[data-bot-row="reviewer"][data-selected="true"]')).toBeVisible();
    await expect(chat).toContainText("all 24 accessibility tests passed");
    await expect(box).toBeEditable();
    // Strict Mode mounts twice. Every prior subscription must close, with exactly one live on A.
    await expect.poll(() => page.evaluate(() => {
      const frames = (window as unknown as Fixture).__goat2Fake.received;
      const closed = new Set(frames.filter((f) => f.type === "unsubscribe").map((f) => f.subId));
      const reads = frames.filter((f) => f.type === "subscribe_thread").filter((f) => f.threadId === "hub-reviewer");
      const nodes = reads.map((f) => f.machine?.nodeId);
      return {
        visits: nodes.filter((node, i) => i === 0 || node !== nodes[i - 1]),
        live: reads.filter((f) => !closed.has(f.subId)).map((f) => f.machine?.nodeId),
      };
    })).toEqual({ visits: ["Studio", "Laptop", "Studio"], live: ["Studio"] });
    await expect(box).not.toContainText("Unsent review notes");
    await expect.poll(sends).toHaveLength(1);
    const parked = await page.evaluate(() => {
      const drafts = JSON.parse(localStorage.getItem("goat2:composer-drafts:v1")!).byKey;
      return Object.keys(drafts).filter((key) => drafts[key].text === "Unsent review notes for Studio");
    });
    expect(parked).toEqual(['bot:pool:["fleet","Studio","origin/reviewer","hub-reviewer","1","1"]']);
    await shot("rebound");
    await box.fill("Review the final diff.");
    await box.press("Enter");
    await expect.poll(sends).toMatchObject([
      { threadId: "hub-reviewer", expectedPoolOwner: { generation: "1" } },
      { threadId: "hub-reviewer", machine: { nodeId: "Studio" }, expectedPoolOwner: { nodeId: "Studio", clusterId: "fleet", generation: "3", rosterRevision: "1" }, text: "Review the final diff." },
    ]);
    await page.locator('[data-tile="main"]').click();
    await expect(chat).toContainText("All three build targets passed");
    await shot("main");
    await box.fill("Please prepare the announcement.");
    await box.press("Enter");
    await expect.poll(sends).toMatchObject([{ threadId: "hub-reviewer" }, { threadId: "hub-reviewer" }, { threadId: "hub-main", machine: { nodeId: "Studio" }, expectedPoolOwner: { nodeId: "Studio", generation: "3" }, text: "Please prepare the announcement." }]);
  });
}
