import { expect, test, type Locator, type Page } from "@playwright/test";
import {
  addProjectViaUi,
  createGitProject,
  openThreadsMode,
  saveFailureArtifacts,
  selectModelAndEffort,
  sendComposerMessage,
  startRealHost,
  waitForRunToFinish,
  waitForTimelineText,
} from "./harness";

test.setTimeout(175_000);

const model = /GPT-6\.1 Terra|gpt-6\.1-terra/i;
const rows = (page: Page) => page.locator('[data-sidebar-row][data-testid^="sidebar-row-"]');
const rowById = (page: Page, threadId: string) =>
  page.locator(`[data-sidebar-row$=":${threadId}"][data-testid^="sidebar-row-"]`);

async function sendTurn(page: Page, prompt: string, answer: string): Promise<string> {
  await selectModelAndEffort(page, model, "low");
  await sendComposerMessage(page, prompt);
  await waitForTimelineText(page, answer);
  await waitForRunToFinish(page);
  const threadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
  expect(threadId).toBeTruthy();
  return threadId!;
}

async function menuAction(page: Page, row: Locator, name: string) {
  await row.click({ button: "right" });
  await page.getByRole("menuitem", { name, exact: true }).click();
}

async function settings(page: Page) {
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
}

test("D16 sidebar operations, search and project filter", async ({ page }) => {
  const host = await startRealHost("D16");
  try {
    const alphaProject = createGitProject("D16", "proj-alpha");
    const betaProject = createGitProject("D16", "proj-beta");
    await openThreadsMode(page, host);
    await addProjectViaUi(page, alphaProject);
    const alphaId = await sendTurn(page, "Reply ALPHA_D16", "ALPHA_D16");
    await addProjectViaUi(page, betaProject);
    const betaId = await sendTurn(page, "Reply BETA_D16", "BETA_D16");
    const alpha = rowById(page, alphaId);
    const beta = rowById(page, betaId);
    await expect(alpha).toBeVisible();
    await expect(beta).toBeVisible();
    const alphaTitle = (await alpha.locator("span[dir]").first().innerText()).trim();
    const betaTitle = (await beta.locator("span[dir]").first().innerText()).trim();

    await menuAction(page, alpha, "Pin thread");
    await expect(alpha.getByRole("button", { name: "Unpin thread" })).toBeVisible();
    await menuAction(page, alpha, "Unpin thread");
    await expect(alpha.getByRole("button", { name: "Unpin thread" })).toHaveCount(0);

    await alpha.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Snooze", exact: true }).hover();
    await page.getByRole("menuitem", { name: /In 1 hour/i }).click();
    const snoozed = page.getByTestId("sidebar-snoozed-shelf-toggle");
    await expect(snoozed).toBeVisible();
    if (await snoozed.getAttribute("aria-expanded") !== "true") await snoozed.click();
    await expect(alpha).toBeVisible();
    await menuAction(page, alpha, "Wake thread");
    await expect(snoozed).toHaveCount(0);
    // An idle woken thread may return to the settled Threads shelf; expand it if collapsed.
    const settledBeforeDone = page.getByTestId("sidebar-settled-shelf-toggle");
    if (!(await alpha.isVisible().catch(() => false)) && (await settledBeforeDone.isVisible().catch(() => false))) {
      await settledBeforeDone.click();
    }
    await expect(alpha).toBeVisible();

    await beta.click();
    await menuAction(page, alpha, "Mark done");
    const settled = page.getByTestId("sidebar-settled-shelf-toggle");
    await expect(settled).toBeVisible();
    if (await settled.getAttribute("aria-expanded") === "true") await settled.click();
    await expect(alpha).toHaveCount(0);
    await settled.click();
    await expect(alpha).toBeVisible();
    await menuAction(page, alpha, "Reopen");
    await expect(alpha.getByLabel("Reopen")).toHaveCount(0);

    const search = page.getByRole("combobox", { name: "Search threads" });
    await search.fill(alphaTitle);
    const results = page.getByRole("listbox", { name: "Thread search results" });
    await expect(results).toContainText(alphaTitle);
    if (betaTitle !== alphaTitle) {
      await expect(results).not.toContainText(betaTitle);
    }
    await search.clear();
    await page.getByLabel("Filter threads by project", { exact: true }).click();
    await page.getByRole("option", { name: "proj-alpha", exact: true }).click();
    await page.keyboard.press("Escape");
    await expect(alpha).toBeVisible();
    await expect(beta).toHaveCount(0);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D16", String(err));
    throw err;
  } finally {
    await host.stop();
  }
});

test("D17 answer a pending question in Inbox and resume", async ({ page }) => {
  const host = await startRealHost("D17");
  try {
    const project = createGitProject("D17");
    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    await selectModelAndEffort(page, model, "low");
    await sendComposerMessage(page, 'Call goat_ask with kind question, summary "D17 color", questions [{id:"color",header:"Color",question:"Choose D17 color?",options:[{label:"Red (Recommended)",description:"Red"},{label:"Blue",description:"Blue"}]}]. After the answer reply D17_RESUMED.');
    await expect(page.locator("[data-chat-composer-top-drawer]")).toContainText("Choose D17 color?", { timeout: 90_000 });
    await page.locator('[data-rail-inbox] [role="button"]').click();
    const inbox = page.locator("[data-goat2-inbox]");
    const inboxItem = inbox.locator("[data-inbox-item]").filter({ hasText: "Choose D17 color?" }).first();
    await expect(inboxItem).toBeVisible();
    // GOAT 2 design (docs/structure/71_inbox.md): Inbox opens the waiting thread with the question dock ready.
    await inboxItem.click();
    await expect(page.locator("[data-chat-composer-top-drawer]")).toContainText("Choose D17 color?", { timeout: 20_000 });
    await page.getByRole("button", { name: /Red \(Recommended\)/ }).click();
    await page.getByRole("button", { name: /^Submit answer/ }).click();
    await waitForTimelineText(page, "D17_RESUMED");
    await waitForRunToFinish(page);
    await page.locator('[data-rail-inbox] [role="button"]').click();
    await expect(inbox.locator("[data-inbox-item]")).toHaveCount(0);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D17", String(err));
    throw err;
  } finally {
    await host.stop();
  }
});

test("D18 usage after a real turn", async ({ page }) => {
  const host = await startRealHost("D18");
  try {
    const project = createGitProject("D18");
    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    await sendTurn(page, "Reply USAGE_D18", "USAGE_D18");
    await page.keyboard.press("ControlOrMeta+u");
    const usage = page.locator("[data-goat2-usage]");
    await expect(usage).toBeVisible();
    await usage.getByRole("button", { name: "Remaining", exact: true }).click();
    await expect(usage.getByText("Loading live provider rate limits…")).toHaveCount(0, { timeout: 30_000 });
    await expect(usage.locator('[data-usage-provider-section="codex"]')).toContainText(/\d/);
    await usage.getByRole("button", { name: "Tokens & cost", exact: true }).click();
    await expect(usage).toContainText("By type");
    await expect(usage).toContainText("By model");
    await expect(usage.locator("[data-usage-daily-chart]")).toBeVisible();
    await expect(usage).toContainText(/[1-9][\d,.]*\s*(?:[kKmM])?\s+tokens/i);
    await expect(usage.getByRole("alert")).toHaveCount(0);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D18", String(err));
    throw err;
  } finally {
    await host.stop();
  }
});

test("D19 providers and sidebar row layout settings", async ({ page }) => {
  const host = await startRealHost("D19");
  try {
    const project = createGitProject("D19");
    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    const layoutId = await sendTurn(page, "Reply LAYOUT_D19", "LAYOUT_D19");
    await settings(page);
    const nav = page.locator("[data-settings-nav]");
    await nav.getByRole("button", { name: "Providers", exact: true }).click();
    const providers = page.locator("[data-providers-sidebar]");
    await expect(providers.locator('[data-provider-row="codex"]')).toContainText(/Ready/i, { timeout: 30_000 });
    for (const provider of await providers.locator("[data-provider-row]").all()) {
      await expect(provider).toContainText(/Ready|Off|Not found|Not installed|sign.in|install|repair|checking|unavailable/i);
    }
    for (const [choice, testId, min, max] of [
      ["One-line", "sidebar-row-slim", 0, 42],
      ["Two-line", "sidebar-row-card", 48, 1000],
    ] as const) {
      await nav.getByRole("button", { name: "General", exact: true }).click();
      await page.getByRole("combobox", { name: "Sidebar row layout" }).click();
      await page.getByRole("option", { name: choice, exact: true }).click();
      await page.locator("[data-rail-threads]").click();
      const row = rowById(page, layoutId);
      await expect(row).toHaveAttribute("data-testid", testId);
      const height = (await row.boundingBox())!.height;
      expect(height).toBeGreaterThanOrEqual(min);
      expect(height).toBeLessThanOrEqual(max);
      if (choice === "One-line") await settings(page);
    }
  } catch (err) {
    await saveFailureArtifacts(page, host, "D19", String(err));
    throw err;
  } finally {
    await host.stop();
  }
});

test("D20 background completion marks a thread unread until opened", async ({ page }) => {
  const host = await startRealHost("D20");
  try {
    const project = createGitProject("D20");
    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    const aId = await sendTurn(page, "Reply THREAD_A_D20", "THREAD_A_D20");
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    const bId = await sendTurn(page, "Reply THREAD_B_D20", "THREAD_B_D20");
    const a = rowById(page, aId);
    const b = rowById(page, bId);
    await a.click();
    await selectModelAndEffort(page, model, "low");
    await sendComposerMessage(page, "Run shell command sleep 12 && echo BG_D20_DONE then reply BG_D20_DONE");
    await expect(page.getByRole("button", { name: "Stop" })).toBeVisible({ timeout: 20_000 });
    await b.click();
    // Ordinary, non-virtualized rows encode unread as a 600-weight title in a generated stylesheet.
    const title = a.locator("span[dir]").first();
    await expect.poll(async () => Number(await title.evaluate((el) => getComputedStyle(el).fontWeight)), { timeout: 100_000 }).toBeGreaterThanOrEqual(600);
    await a.click();
    await waitForTimelineText(page, "BG_D20_DONE");
    await waitForRunToFinish(page);
    await expect.poll(async () => Number(await title.evaluate((el) => getComputedStyle(el).fontWeight))).toBeLessThan(600);
  } catch (err) {
    await saveFailureArtifacts(page, host, "D20", String(err));
    throw err;
  } finally {
    await host.stop();
  }
});
