import { expect, test } from "@playwright/test";
import type { FakeHost } from "../src/host/fakeHost.ts";

test("mentions a thread that is in host search but not the loaded cards", async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="t-copy"]')).toBeVisible();
  // Add an index-only thread after the card subscription has caught up.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: FakeHost }).__goat2Fake;
    const original = fake.world.threads["t-copy"]!;
    fake.world.threads["t-older-index-only"] = {
      ...original,
      card: { ...original.card, id: "t-older-index-only", title: "Obsidian archive investigation", updatedAt: "2026-11-01T00:00:00Z" },
    };
    for (let i = 0; i < 24; i++) {
      const extra = i % 3 === 0 ? { kind: "bot" as const } : i % 3 === 1 ? { kind: "worker" as const } : { sideChatOf: "t-copy" };
      fake.world.threads[`t-index-crowd-${i}`] = {
        ...original,
        card: { ...original.card, ...extra, id: `t-index-crowd-${i}`, title: `Obsidian crowd ${i}`, updatedAt: `2026-11-29T00:00:${String(i).padStart(2, "0")}Z` },
      };
    }
    for (const [id, extra] of Object.entries({
      bot: { kind: "bot" as const }, worker: { kind: "worker" as const },
      side: { sideChatOf: "t-copy" }, peer: { machine: { nodeId: "m2", name: "Mac Studio" } },
    })) {
      fake.world.threads[`t-index-${id}`] = {
        ...original, card: { ...original.card, ...extra, id: `t-index-${id}`, title: `Obsidian ${id}` },
      };
    }
    const send = fake.send.bind(fake);
    fake.send = (frame) => {
      if (frame.type === "search_threads" && frame.query === "obsi") {
        (window as unknown as { releaseComposerSearch: () => void }).releaseComposerSearch = () => send(frame);
      } else send(frame);
    };
  });
  const input = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  await input.fill("@obs");
  const older = page.locator('[data-composer-item-id="thread:t-older-index-only"]');
  await expect(older).toBeVisible();
  for (const id of ["bot", "worker", "side"]) await expect(page.locator(`[data-composer-item-id="thread:t-index-${id}"]`)).toHaveCount(0);
  const peer = page.locator('[data-composer-item-id="thread:m2:t-index-peer"]');
  await expect(peer).toContainText("Thread · Mac Studio");
  await input.press("End");
  await input.press("i");
  await expect.poll(() => page.evaluate(() => typeof (window as unknown as { releaseComposerSearch?: () => void }).releaseComposerSearch)).toBe("function");
  await expect(older).toBeVisible();
  await page.evaluate(() => (window as unknown as { releaseComposerSearch: () => void }).releaseComposerSearch());
  await expect(older).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("mention.png") });
  await peer.click();
  await expect(input).toContainText("Obsidian peer");
  await expect(input.locator('[data-composer-thread-host="m2"]')).toHaveAttribute(
    "data-composer-chip-source",
    "[Thread: Obsidian peer](thread:m2:t-index-peer)",
  );
});
