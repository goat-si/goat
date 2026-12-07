import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

const threadId = "t-copy";
const runId = "changed-files-test";
const screenshots = join(homedir(), ".cache/goat2/scratch/l5/changed-files-final");
mkdirSync(screenshots, { recursive: true });
type FixtureHost = { world: { threads: Record<string, unknown> }; threadSubs: Map<string, string>; append: (thread: unknown, event: unknown) => void; drop: () => void; reconnect: () => void };

async function appendLargeFixture(page: Page, fixtureThreadId: string, hostOnly = false) {
  await page.evaluate(async ({ fixtureThreadId, runId, hostOnly }) => {
    const modulePath = "/src/host/fakeHost.ts";
    const { item } = await import(/* @vite-ignore */ modulePath);
    type Frame = { type: string; reqId?: string; threadId?: string; scope?: string; runId?: string; paths?: string[] };
    const fake = (window as unknown as { __goat2Fake: FixtureHost & { send: (frame: Frame) => void; emit: (frame: unknown) => void; csDiffCalls?: number } }).__goat2Fake;
    const files = ["README.md", "package.json", ...Array.from({ length: 26 }, (_, i) => `packages/shared/deep/${i % 2 ? "components" : "state"}/file-${i}.${i % 2 ? "tsx" : "ts"}`)];
    const originalSend = fake.send.bind(fake);
    fake.send = (frame) => {
      if (frame.type === "vcs_diff") {
        if (frame.scope === "turn" && frame.runId === runId) fake.csDiffCalls = (fake.csDiffCalls ?? 0) + 1;
        fake.emit({ type: "vcs_diff", reqId: frame.reqId, threadId: frame.threadId, diff: { scope: frame.scope, state: "ready", runId, turn: 1, from: "1".repeat(40), to: "2".repeat(40), files: files.map((path) => ({ path, previousPath: null, changeType: "change", additions: 3, deletions: 2 })), totals: { count: 28, additions: 84, deletions: 56 }, turns: [{ turn: 1, runId, status: "ready", capturedAt: new Date().toISOString(), files: { count: 28, additions: 84, deletions: 56 } }] } });
      } else if (frame.type === "vcs_patch") {
        const patch = (frame.paths ?? []).map((path) => `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -1 +1,2 @@\n-old\n+new\n+extra\n`).join("");
        fake.emit({ type: "vcs_patch", reqId: frame.reqId, threadId: frame.threadId, patch: { patch, truncated: false } });
      } else originalSend(frame);
    };
    const thread = fake.world.threads[fixtureThreadId];
    const at = new Date().toISOString();
    fake.append(thread, { type: "input.accepted", inputId: "cf-large-input", from: { kind: "user" }, mode: "followup", text: "Update the project", clientRequestId: "cf-large-input" });
    fake.append(thread, { type: "run.started", runId, inputIds: ["cf-large-input"], generation: 1, engineRef: null });
    if (!hostOnly) for (const [index, path] of files.entries()) fake.append(thread, { type: "item.completed", runId, engineLocator: null, item: item(fixtureThreadId, runId, `cf-large-${index}`, at, { type: "file_change", fileName: path, additions: 2, deletions: 1 }) });
    fake.append(thread, { type: "item.completed", runId, engineLocator: null, item: item(fixtureThreadId, runId, "cf-large-message", at, { type: "assistant_message", messageId: "cf-large-message", text: "The project is updated.", streaming: false }) });
    fake.append(thread, { type: "run.finished", runId, outcome: "completed" });
  }, { fixtureThreadId, runId, hostOnly });
}

async function appendFixture(page: Page, fixtureThreadId = threadId) {
  await page.evaluate(async ({ threadId, runId }) => {
    const modulePath = "/src/host/fakeHost.ts";
    const { item } = await import(/* @vite-ignore */ modulePath);
    const fake = (window as unknown as { __goat2Fake: FixtureHost }).__goat2Fake;
    const thread = fake.world.threads[threadId];
    const at = new Date().toISOString();
    const append = (event: unknown) => fake.append(thread, event);
    append({ type: "input.accepted", inputId: "cf-input", from: { kind: "user" }, mode: "followup", text: "Change the files", clientRequestId: "cf-input" });
    append({ type: "run.started", runId, inputIds: ["cf-input"], generation: 1, engineRef: null });
    append({ type: "child.started", childThreadId: "t-fix-empty", task: "Review the changes", byItemId: "cf-child" });
    append({ type: "item.completed", runId, engineLocator: null, item: item(threadId, runId, "cf-edit", at, { type: "file_change", fileName: "README.md", additions: 1, deletions: 0 }) });
    append({ type: "item.completed", runId, engineLocator: null, item: item(threadId, runId, "cf-edit-2", at, { type: "file_change", fileName: "src/example.ts", additions: 2, deletions: 1 }) });
    append({ type: "item.completed", runId, engineLocator: null, item: item(threadId, runId, "cf-message", at, { type: "assistant_message", messageId: "cf-message", text: "Delegating the review.", streaming: false, phase: "commentary" }) });
  }, { threadId: fixtureThreadId, runId });
}

async function finishFixture(page: Page, id = threadId) {
  await page.evaluate(async ({ id, runId }) => {
    const modulePath = "/src/host/fakeHost.ts";
    const { item } = await import(/* @vite-ignore */ modulePath);
    const fake = (window as unknown as { __goat2Fake: FixtureHost }).__goat2Fake;
    const thread = fake.world.threads[id];
    const at = new Date().toISOString();
    fake.append(thread, { type: "item.completed", runId, engineLocator: null, item: item(id, runId, "cf-tool", at, { type: "dynamic_tool", toolName: "review", input: null, toolSummary: "Review changes" }) });
    fake.append(thread, { type: "item.completed", runId, engineLocator: null, item: item(id, runId, "cf-final", at, { type: "assistant_message", messageId: "cf-final", text: "All changes are complete.", streaming: false, phase: "final_answer" }) });
    fake.append(thread, { type: "run.finished", runId, outcome: "completed" });
  }, { id, runId });
}

test("changed files appear exactly once under the final answer after the run finishes", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid=sidebar-row-card]`).click();
  const timeline = page.locator(`[data-timeline="${threadId}"]`);
  await expect(timeline).toBeVisible();
  await appendFixture(page);
  await expect(timeline).toContainText("Delegating the review.");
  await page.screenshot({ path: `${screenshots}/${process.env.CF_BEFORE ? "before" : "running"}.png` });
  await expect(page.locator(`[data-changed-files-card="${runId}"]`)).toHaveCount(0);
  await finishFixture(page);
  const card = page.locator(`[data-changed-files-card="${runId}"]`);
  await expect(card).toBeVisible();
  await expect(card).toHaveCount(1);
  await expect(timeline.locator('[data-message-id="cf-final"]')).toContainText("All changes are complete.");
  await expect(timeline.locator('[data-message-id="cf-final"]')).toContainText("2 files changed");
  expect(await timeline.locator('[data-message-id="cf-final"]').evaluate((row) => {
    const answer = row.querySelector("[data-thread-find-text]");
    const card = row.querySelector("[data-changed-files-card]");
    const copy = row.querySelector('[aria-label="Copy message"]');
    return Boolean(answer && card && copy && (answer.compareDocumentPosition(card) & Node.DOCUMENT_POSITION_FOLLOWING) && (card.compareDocumentPosition(copy) & Node.DOCUMENT_POSITION_FOLLOWING));
  })).toBe(true);
  await expect(card).toHaveAttribute("data-changed-files-state", "collapsed");
  const toggle = card.locator('[data-changed-files-header] button').first();
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(card.locator('[data-changed-file-row]')).toHaveCount(0);
  await toggle.click();
  await expect(card).toHaveAttribute("data-changed-files-state", "tree");
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(card.locator('[data-changed-file-row="README.md"]')).toBeVisible();
  await card.getByRole("button", { name: /src/ }).click();
  await expect(card.locator('[data-changed-file-row="src/example.ts"]')).toBeVisible();
  await page.screenshot({ path: `${screenshots}/after.png` });
  await toggle.click();
  await expect(card.locator('[data-changed-file-row]')).toHaveCount(0);
  await toggle.click();
  await card.getByRole("button", { name: "Open diff" }).click();
  await expect(page.locator("[data-diff-panel-not-git]")).toBeVisible();
  await page.evaluate(() => { const fake = (window as unknown as { __goat2Fake: FixtureHost }).__goat2Fake; fake.drop(); fake.reconnect(); });
  await expect(timeline).toContainText("All changes are complete.");
  await expect(card).toBeVisible();
  await expect(card).toHaveCount(1);
});

test("bot chat exposes the finished turn's files and opens Diff", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=2R-1");
  const timeline = page.locator('[data-bot-timeline="t-reviewer"]');
  await expect(timeline).toBeVisible();
  await appendFixture(page, "t-reviewer");
  await expect(timeline).toContainText("Delegating the review.");
  await expect(page.locator(`[data-changed-files-card="${runId}"]`)).toHaveCount(0);
  await finishFixture(page, "t-reviewer");
  const card = page.locator(`[data-changed-files-card="${runId}"]`);
  await expect(card).toBeVisible();
  await card.locator('[data-changed-files-header] button').first().click();
  await card.locator('[data-changed-file-row="README.md"]').click();
  await expect(page.locator("[data-diff-panel-not-git]")).toBeVisible();
  await page.getByRole("tab", { name: "Diff" }).hover();
  // The tab's x is mouse-only (aria-hidden; the keyboard closes a tab with Delete).
  await page.locator('[data-right-panel-tabbar] button[aria-label="Close Diff"]').click();
  await expect(page.getByRole("button", { name: "Back to overview" })).toHaveCount(0);
});

test("opening a thread replays a finished turn with its files under the final answer", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await expect.poll(() => page.evaluate((id) => {
    const fake = (window as unknown as { __goat2Fake?: FixtureHost }).__goat2Fake;
    return fake !== undefined && ![...fake.threadSubs.values()].includes(id);
  }, threadId)).toBe(true);
  await appendFixture(page);
  await finishFixture(page);
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid=sidebar-row-card]`).click();
  const timeline = page.locator(`[data-timeline="${threadId}"]`);
  await expect(timeline).toContainText("All changes are complete.");
  const card = page.locator(`[data-changed-files-card="${runId}"]`);
  await expect(card).toBeVisible();
  await expect(card).toHaveCount(1);
  await expect(timeline.locator('[data-message-id="cf-final"]')).toContainText("2 files changed");
  await expect(card).toHaveAttribute("data-changed-files-state", "collapsed");
  await card.locator('[data-changed-files-header] button').first().click();
  await expect(card.locator('[data-changed-file-row="README.md"]')).toBeVisible();
});

for (const surface of ["thread", "bot"] as const) {
  test(`28-file ${surface} details stay compact and open the full diff`, async ({ page }) => {
    await page.setViewportSize({ width: surface === "thread" ? 1440 : 1024, height: 900 });
    await page.goto(surface === "thread" ? "/?fake=1NEM-1" : "/?fake=2R-1");
    const id = surface === "thread" ? "t-copy" : "t-reviewer";
    if (surface === "thread") {
      await page.getByTestId("sidebar-settled-shelf-toggle").click();
      await page.locator(`[data-sidebar-row="goat2-local:${id}"][data-testid=sidebar-row-card]`).click();
    }
    const timeline = page.locator(surface === "thread" ? `[data-timeline="${id}"]` : `[data-bot-timeline="${id}"]`);
    await expect(timeline).toBeVisible();
    await appendLargeFixture(page, id);
    await expect(timeline).toContainText("The project is updated.");
    const card = page.locator(`[data-changed-files-card="${runId}"]`);
    await expect(card).toHaveAttribute("data-changed-files-state", "collapsed");
    await expect(card).toContainText("28 files changed");
    await expect(card).toContainText("+84");
    await expect(card).toContainText("-56");
    await expect(card.locator(".text-diff-addition-foreground").first()).toHaveText("+84");
    await expect(card.locator(".text-diff-deletion-foreground").first()).toHaveText("-56");
    expect((await card.boundingBox())!.height).toBeLessThanOrEqual(48);
    await page.screenshot({ path: `${screenshots}/${surface}-28-collapsed.png` });
    await card.locator('[data-changed-files-header] button').first().click();
    await expect(card).toHaveAttribute("data-changed-files-state", "tree");
    await expect(card.getByText("packages/shared/deep")).toBeVisible();
    await expect(card.locator('[data-changed-file-row="README.md"]')).toBeVisible();
    await card.getByRole("button", { name: "Expand all folders" }).click();
    await expect(card.locator('[data-changed-file-row="packages/shared/deep/components/file-1.tsx"]')).toBeVisible();
    await expect(card.locator("[data-changed-file-row]")).toHaveCount(20);
    const showAll = card.locator(`[data-changed-files-show-all="${runId}"]`);
    await expect(showAll).toHaveText("Show all 28 files");
    expect((await card.boundingBox())!.height).toBeLessThanOrEqual(360);
    await page.screenshot({ path: `${screenshots}/${surface}-28-open.png` });
    await showAll.click();
    await expect(page.locator("[data-diff-panel-not-git]")).toHaveCount(0);
    await expect(page.getByRole("button", { name: /Diff scope/ })).toBeVisible();
    await expect(page.getByText("Loading code...")).toHaveCount(0, { timeout: 30_000 });
    await page.screenshot({ path: `${screenshots}/${surface}-28-diff.png` });
  });
}

test("a bot answer shows files discovered only by the host checkpoint", async ({ page }) => {
  await page.goto("/?fake=2R-1");
  const timeline = page.locator('[data-bot-timeline="t-reviewer"]');
  await expect(timeline).toBeVisible();
  await appendLargeFixture(page, "t-reviewer", true);
  await expect(page.locator(`[data-changed-files-card="${runId}"]`)).toContainText("28 files changed");
  await expect(page.locator(`[data-changed-files-card="${runId}"]`)).toContainText("+84");
});

test("reopening a thread reuses its completed turn diff", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid=sidebar-row-card]`).click();
  await appendLargeFixture(page, threadId, true);
  await expect(page.locator(`[data-changed-files-card="${runId}"]`)).toContainText("28 files changed");
  const count = () => page.evaluate(() => (window as unknown as { __goat2Fake: { csDiffCalls?: number } }).__goat2Fake.csDiffCalls ?? 0);
  expect(await count()).toBe(1);
  await page.locator('[data-sidebar-row="goat2-local:t-billing"][data-testid=sidebar-row-card]').click();
  await expect(page.locator('[data-timeline="t-billing"]')).toBeVisible();
  await page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid=sidebar-row-card]`).click();
  await expect(page.locator(`[data-changed-files-card="${runId}"]`)).toContainText("28 files changed");
  await expect(page.locator(`[data-changed-files-card="${runId}"]`)).toHaveAttribute("data-changed-files-state", "collapsed");
  expect(await count()).toBe(1);
});

test("interrupted commentary shows binary changes beneath the message", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator(`[data-sidebar-row="goat2-local:${threadId}"][data-testid=sidebar-row-card]`).click();
  const timeline = page.locator(`[data-timeline="${threadId}"]`);
  await expect(timeline).toBeVisible();
  await page.evaluate(async ({ threadId, runId }) => {
    const modulePath = "/src/host/fakeHost.ts";
    const { item } = await import(/* @vite-ignore */ modulePath);
    const fake = (window as unknown as { __goat2Fake: FixtureHost }).__goat2Fake;
    const thread = fake.world.threads[threadId];
    const at = new Date().toISOString();
    fake.append(thread, { type: "input.accepted", inputId: "binary-input", from: { kind: "user" }, mode: "followup", text: "Edit image", clientRequestId: "binary-input" });
    fake.append(thread, { type: "run.started", runId, inputIds: ["binary-input"], generation: 1, engineRef: null });
    fake.append(thread, { type: "item.completed", runId, engineLocator: null, item: item(threadId, runId, "binary-edit", at, { type: "file_change", fileName: "image.png", changes: [{ operation: "update", path: "image.png", fileType: "binary" }] }) });
    fake.append(thread, { type: "item.completed", runId, engineLocator: null, item: item(threadId, runId, "binary-commentary", at, { type: "assistant_message", messageId: "binary-commentary", text: "Updating the image.", streaming: false, phase: "commentary" }) });
    fake.append(thread, { type: "run.finished", runId, outcome: "interrupted" });
  }, { threadId, runId });
  const row = timeline.locator('[data-message-id="binary-commentary"]');
  await expect(row).toContainText("Updating the image.");
  const card = row.locator(`[data-changed-files-card="${runId}"]`);
  await expect(card).toBeVisible();
  await expect(card).toHaveAttribute("data-changed-files-state", "collapsed");
  await expect(card.locator("[data-changed-file-row]")).toHaveCount(0);
  await card.locator('[data-changed-files-header] button').first().click();
  await expect(card.locator('[data-changed-file-row="image.png"] [data-changed-file-binary]')).toHaveText("Binary");
});
