import { expect, test } from "@playwright/test";

test.use({ viewport: { width: 1536, height: 1024 }, locale: "en-US", reducedMotion: "reduce" });

test("Worker graph shows mixed results and opens a worker under a launched thread", async ({ page }, testInfo) => {
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41));
  await page.goto("/?fake=worker-graph");
  await expect(page.locator('[data-timeline="t-atlas"]')).toBeVisible({ timeout: 20_000 });
  await page.getByRole("button", { name: "Worker graph", exact: true }).click();

  const graph = page.getByRole("region", { name: "Worker graph" });
  await expect(graph.getByText("Orchestrator", { exact: true })).toBeVisible();
  const branches = graph.getByRole("list", { name: "Atlas release", exact: true });
  await expect(branches.getByText("Delegated task", { exact: true })).toHaveCount(4);
  await expect(branches.getByRole("button", { name: /Build package/ })).toContainText("Running");
  await expect(branches.getByRole("button", { name: /Pick rollout/ })).toContainText("Waiting");
  await expect(branches.getByRole("button", { name: /Check links/ })).toContainText("Failed");
  await expect(branches.getByRole("button", { name: /Browser QA/ })).toContainText("Launched");
  const qa = branches.getByRole("list", { name: "Browser QA", exact: true });
  const tabs = qa.getByRole("button", { name: /Tab order/ });
  await expect(tabs).toContainText("Done");
  await graph.screenshot({ path: testInfo.outputPath("worker-graph.png"), animations: "disabled" });

  await tabs.click();
  await expect(page.locator('[data-timeline="t-atlas-tabs"]')).toContainText("Tab moves from Search to Filters to Apply.");
});
