import { expect, test, type Page } from "@playwright/test";
import type { FakeHost } from "../src/host/fakeHost.ts";
import type { ClientFrame } from "../src/host/wire.ts";

// #6208: with "Show bot conversations in Threads" on, a Hub bot conversation opened from the Threads list sends under
// the Hub's fence (botId + expectedPoolOwner), as Bot Home does; once the Hub moved, nothing goes out and the text stays.
type Fixture = { __goat2Fake: FakeHost; hubSends: ClientFrame[]; moveHub: (nodeId: string, generation: string) => void };

async function linkSecondary(page: Page) {
  await page.evaluate(() => {
    const fixture = window as unknown as Fixture;
    const host = fixture.__goat2Fake;
    const feeds = host as unknown as { emit(frame: unknown): void; cardSubs: Set<string>; hostStatusSubs: Set<string> };
    const send = host.send.bind(host);
    const template = host.world.threads["t-reviewer"]!;
    const names = ["Studio GOAT", "Code Review"];
    const bots = host.world.bots.slice(0, 2).map((bot, i) => {
      const id = "hub-" + bot.botId;
      const text = ["The release is ready and the changelog is updated.", "I checked the search changes on Studio. All 24 accessibility tests passed."][i]!;
      const card = { ...template.card, id, title: names[i]!, botId: bot.botId, status: "idle" as const, needsYou: null, latestAnswerExcerpt: text, appliedSeq: 5, children: { running: 0, total: 0 } };
      const lines = template.lines.filter((line) => ["thread.created", "input.accepted", "run.started", "item.completed", "run.finished"].includes(line.type)).map((line, j) => {
        const base = { ...line, seq: j + 1 };
        if (base.type === "thread.created") return { ...base, title: names[i]!, botId: bot.botId };
        if (base.type === "input.accepted") return { ...base, from: { kind: "user" as const }, text: i === 1 ? "How did the search review go?" : "Can we publish today's release?" };
        if (base.type === "item.completed" && base.item.type === "assistant_message") return { ...base, item: { ...base.item, threadId: id, text } };
        return base;
      });
      host.world.threads[id] = { card, lines };
      return { ...bot, role: i === 0 ? "main" as const : "member" as const, sessionThreadId: id, name: names[i]! };
    });
    fixture.hubSends = [];
    host.send = (frame) => {
      if (frame.type === "list_bots" || frame.type === "send_input") {
        fixture.hubSends.push(frame);
        feeds.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: frame.type === "list_bots" ? { bots } : {} });
      } else send(frame);
    };
    fixture.moveHub = (nodeId, generation) => {
      for (const subId of feeds.hostStatusSubs) feeds.emit({
        type: "host_status", subId, remoteBots: true, remotePanels: true, poolMain: { nodeId, botId: bots[0]!.botId },
        poolOwner: { v: 1, clusterId: "fleet", nodeId, generation, rosterRevision: "1", phase: "ready",
          roster: Object.fromEntries(bots.map((bot) => ["origin/" + bot.botId, bot.botId])) },
      });
    };
    fixture.moveHub("Studio", "1");
    for (const subId of feeds.cardSubs) for (const bot of bots) {
      const card = host.world.threads[bot.sessionThreadId]!.card;
      feeds.emit({ type: "card_changed", subId, card: { ...card, botId: bot.botId, machine: { nodeId: "Studio", name: "Studio" }, cardSeq: 101 } });
    }
  });
}

for (const theme of ["light", "dark"] as const) {
  test("a Hub bot conversation opened from Threads sends with the Hub fence in " + theme, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme });
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.addInitScript(() => localStorage.setItem("goat2:threads:show-bot-conversations", "1"));
    await page.goto("/?fake=2R-1");
    await expect(page.getByText(/Finished reviewing opencodex/).first()).toBeVisible();
    await linkSecondary(page);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await page.getByRole("combobox", { name: "Search threads" }).fill("Code Review");
    await page.getByRole("listbox", { name: "Thread search results" }).getByRole("option", { name: /^Code Review/ }).click();
    const main = page.locator("[data-thread-main]");
    await expect(main).toContainText("All 24 accessibility tests passed");
    const box = main.getByRole("textbox").first();
    await box.fill("Double-check the keyboard shortcuts.");
    await box.press("Enter");
    const sends = () => page.evaluate(() => (window as unknown as Fixture).hubSends.filter((f) => f.type === "send_input"));
    await expect.poll(sends).toMatchObject([{ threadId: "hub-reviewer", machine: { nodeId: "Studio" }, expectedPoolOwner: { clusterId: "fleet", nodeId: "Studio", generation: "1", rosterRevision: "1" }, text: "Double-check the keyboard shortcuts." }]);
    await expect(main).not.toContainText("Reopen the chat before sending");
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await page.screenshot({ path: test.info().outputPath("sent-" + theme + ".png"), animations: "disabled" });

    // The Hub moved: the conversation on Studio is no longer the Hub's, so nothing goes out and the text stays.
    await page.evaluate(() => (window as unknown as Fixture).moveHub("Laptop", "2"));
    await expect.poll(() => page.evaluate(() => (window as unknown as Fixture).hubSends.filter((f) => f.type === "list_bots" && f.machine?.nodeId === "Laptop").length)).toBeGreaterThan(0);
    await box.fill("Is Studio still the Hub?");
    await box.press("Enter");
    await expect(main).toContainText("The Hub or its bot list changed or is unavailable. Reopen the chat before sending.");
    await expect(box).toContainText("Is Studio still the Hub?");
    await expect.poll(sends).toHaveLength(1);
    await page.screenshot({ path: test.info().outputPath("hub-moved-" + theme + ".png"), animations: "disabled" });
  });
}
