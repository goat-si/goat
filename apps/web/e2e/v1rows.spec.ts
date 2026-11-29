// Lane F wp6: the v1 timeline draws the proposed_plan and compaction items GOAT 2 engines emit (review finding: they
// were invisible), with v1's ProposedPlanCard and ContextCompactionTimelineRow, and nothing is reported as not drawn.
import { expect, test } from "@playwright/test";

test("v1 timeline draws a proposed plan and a compaction", async ({ page }) => {
  const errors: string[] = [];
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=v1-rows");
  await expect(page.locator('[data-timeline-row-kind="proposed-plan"]')).toContainText("Fix the sidebar flicker");
  await expect(page.locator('[data-timeline-row-kind="context-compaction"]')).toBeVisible();
  await expect(page.locator("[data-v1-row-not-drawn]")).toHaveCount(0);
  await expect(page.locator("[data-v1-undecodable]")).toHaveCount(0);
  expect(errors.filter((e) => e.includes("v1 timeline"))).toEqual([]);
});

test("an interrupted run shows v1's 'Run interrupted' line with the host's reason, and no working line", async ({ page }) => {
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=v1-interrupted");
  const marker = page.locator('[data-timeline-row-kind="event"]').filter({ hasText: "Run interrupted" });
  await expect(marker).toContainText("The host restarted before the run finished.");
  await expect(page.getByText(/Working for/)).toHaveCount(0);
  await expect(page.locator("[data-v1-undecodable]")).toHaveCount(0);
});
