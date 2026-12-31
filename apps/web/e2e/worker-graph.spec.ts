import { expect, test } from "@playwright/test";

test.use({ viewport: { width: 1536, height: 1024 }, locale: "en-US", reducedMotion: "reduce" });

test("Inline worker graph filters active workers and opens a previous subagent in its owner's panel", async ({ page }, testInfo) => {
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41));
  await page.goto("/?fake=worker-graph");
  const thread = page.locator('[data-timeline="t-atlas"]');
  await expect(thread).toBeVisible({ timeout: 20_000 });
  const graph = page.getByRole("region", { name: "Worker graph" });
  const button = (name: RegExp | string) => graph.getByRole("button", { name, exact: typeof name === "string" });
  await expect(graph).toBeVisible();
  await expect(page.getByRole("dialog", { name: "Worker graph" })).toHaveCount(0);
  await expect(button(/Build package/)).toContainText("Running");
  await expect(button(/Pick rollout/)).toContainText("Waiting");
  await expect(button(/Browser QA/)).toContainText("Launched");
  await expect(button(/Check links|Tab order/)).toHaveCount(0);
  await expect(page.locator("[data-lineage-active-agents], [data-lineage-previous-group]")).toHaveCount(0);
  await expect(button(/Previous agents/)).toContainText("2");
  expect(await graph.evaluate(el => el.clientWidth <= 320 && el.scrollWidth <= el.clientWidth)).toBe(true);
  await graph.screenshot({ path: testInfo.outputPath("worker-graph.png"), animations: "disabled" });
  await button("Launched").click();
  await expect(button(/Build package/)).toHaveCount(0);
  await button("Subagent").click();
  await expect(button(/Browser QA/)).toHaveCount(0);
  await expect(button(/Build package/)).toContainText("SUB");
  await button(/Previous agents/).click();
  await expect(button(/Check links/)).toContainText("Failed");
  await expect(button(/Tab order/)).toContainText("Done");
  await button(/Tab order/).click();
  await expect(page.locator("[data-agent-detail-status]")).toBeVisible();
  await expect(page.getByText(/Tab moves from Search to Filters to Apply/).first()).toBeVisible();
  await expect(page.getByText("Agent information may be out of date.")).toHaveCount(0);
  await expect(page.getByRole("status", { name: "Loading agents" })).toHaveCount(0);
  await expect(thread).toBeVisible();
});
