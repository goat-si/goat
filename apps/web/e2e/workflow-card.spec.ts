// A background workflow in the real thread view (scenes v1-workflow, -finished, -interrupted): it runs on after its turn in
// the timeline, the sidebar and the agents panel, and can be stopped, opened, found again and resumed.
import { expect, test, type Page } from "@playwright/test";

const NOW = new Date(2026, 10, 28, 15, 41, 0);

async function open(page: Page, scene: string, width = 1440, height = 900) {
  await page.clock.install({ time: NOW });
  await page.setViewportSize({ width, height });
  await page.goto("/?fake=" + scene);
  const card = page.locator("[data-workflow-card]");
  await expect(card).toBeVisible();
  return card;
}

test("a workflow that outlives its turn can be watched and stopped", async ({ page }) => {
  const card = await open(page, "v1-workflow");
  await expect(card).toContainText("Phase 2/3 · 3 running · 5 done · 1 failed · 1 queued");
  await expect(page.locator('[data-v2-item-type="subagent"]')).toContainText("Explore the refund tests");
  // The composer says that the thread still waits, though its turn is done.
  await expect(page.getByText("Waiting on 1 subagent and 1 background task")).toBeVisible();
  // The client no longer holds the call whose turn ended: the script comes from the host when asked for.
  await card.getByRole("button", { name: "Show script" }).click();
  await expect(card.getByLabel("Workflow script")).toContainText('name: "Billing audit"');
  const stop = card.getByRole("button", { name: "Stop Billing audit" });
  await stop.click();
  await expect(card.getByRole("button", { name: "Stopping Billing audit" })).toHaveAttribute("aria-busy", "true");
  // The live list drops it before its item is written. The card stays, without a Stop.
  await expect(card.locator(".workflow-status")).toHaveText("Finishing");
  await expect(card.locator(".workflow-stop")).toHaveCount(0);
  await page.clock.runFor(1600);
  await expect(card.locator(".workflow-status")).toHaveText("Stopped");
  await expect(card.locator(".workflow-stop")).toHaveCount(0);
  await expect(page.locator("[data-workflow-card]")).toHaveCount(1);
});

test("an agent opens in the side panel, with its siblings a step away", async ({ page }) => {
  const card = await open(page, "v1-workflow");
  await card.getByRole("button", { name: "Open export/csv.ts" }).click();
  const facts = page.locator("[data-workflow-agent-facts]");
  await expect(facts).toContainText("currency in src/export/csv.ts");
  await expect(page.locator("[data-agent-stepper-position]")).toHaveText("7/10");
  await page.getByRole("button", { name: "Next agent" }).click();
  await expect(facts).toContainText("currency in src/webhooks/stripe.ts");
});

test("the wake line leads back to the card", async ({ page }) => {
  const card = await open(page, "v1-workflow-finished", 1440, 420);
  const wake = page.locator("[data-workflow-wake] button");
  await expect(wake).toContainText("Billing audit finished");
  await expect(page.getByText("Claude continued after background work finished.")).toHaveCount(0);
  await card.locator(".workflow-toggle").click();
  await wake.scrollIntoViewIfNeeded();
  await wake.click();
  await page.clock.runFor(1000);
  await expect(card.locator(".workflow-title")).toBeInViewport();
});

test("an interrupted workflow resumes with one click", async ({ page }) => {
  const card = await open(page, "v1-workflow-interrupted");
  await card.getByRole("button", { name: "Resume" }).click();
  await expect(card.getByRole("button", { name: "Sent" })).toBeVisible();
  await expect(page.getByText('Resume the workflow "Billing audit" from run wf_7f3a91.')).toBeVisible();
});

test("a phone's drawer shows the agent's whole name", async ({ page }) => {
  const card = await open(page, "v1-workflow", 390, 844);
  await card.getByRole("button", { name: "Open export/csv.ts" }).click();
  const name = page.getByRole("heading", { name: "export/csv.ts" });
  await expect(name).toBeVisible();
  expect(await name.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
});

for (const width of [390, 1440]) {
  test("no sideways overflow at " + width, async ({ page }) => {
    await open(page, "v1-workflow", width);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(0);
  });
}
