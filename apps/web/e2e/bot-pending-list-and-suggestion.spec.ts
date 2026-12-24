// P1-15 in the bot chat, light and dark: the host's next prompt in the empty composer, every request the bot waits on in
// one list, a new one that never takes the answer being typed, and "Only my agents" in Settings.
// PENDING_SHOT_DIR=<dir> keeps the pictures.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";

type Thread = { card: Record<string, unknown>; lines: unknown[] };
type Fake = {
  world: { threads: Record<string, Thread> };
  append(thread: Thread, event: Record<string, unknown>): void;
  emitPromptSuggestion(threadId: string, suggestion: unknown): void;
};

async function shot(page: Page, name: string) {
  const dir = process.env.PENDING_SHOT_DIR;
  if (!dir) return;
  mkdirSync(dir, { recursive: true });
  await page.screenshot({ path: dir + "/" + name + ".png" });
}

const composer = (page: Page) => page.locator('[data-composer-variant="bot"]');
const input = (page: Page) => composer(page).locator('[role="textbox"]').first();
const row = (page: Page, id: string) => page.locator('[data-dock-pending-row="' + id + '"]');

const THREAD = "t-reviewer";

/** Opens Reviewer's chat with nothing waiting in it (the scene starts with one decision open). */
async function openBot(page: Page, scheme: "light" | "dark") {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
  await page.goto("/?fake=2R-1");
  await expect(input(page)).toBeVisible({ timeout: 40_000 });
  await expect.poll(() => page.evaluate(() => document.documentElement.classList.contains("dark"))).toBe(scheme === "dark");
  await expect(composer(page).locator("[data-dock-defer]")).toBeVisible();
  await page.evaluate((id) => {
    const fake = (window as unknown as { __goat2Fake: Fake }).__goat2Fake;
    fake.append(fake.world.threads[id]!, { type: "request.resolved", requestId: "req-merge", outcome: "withdrawn" });
  }, THREAD);
  await expect(composer(page).locator("[data-dock-defer]")).toHaveCount(0);
}

async function ask(page: Page, id: string, kind: "question" | "approval", summary: string) {
  await page.evaluate(({ threadId, id, kind, summary }) => {
    const fake = (window as unknown as { __goat2Fake: Fake }).__goat2Fake;
    const thread = fake.world.threads[threadId]!;
    const at = String(thread.card.updatedAt);
    const waiting = kind === "approval"
      ? { type: "approval_request", requestKind: "command", prompt: summary, options: [{ decision: "decline", label: "Decline" }, { decision: "accept", label: "Approve" }] }
      : { type: "user_input_request", questions: [{ id: "answer", header: "Question", question: summary, options: [{ label: "Staging", description: "Verify it there first" }, { label: "Production", description: "Release it to everyone now" }] }] };
    fake.append(thread, { type: "request.opened", requestId: id, runId: null, itemId: null, kind, summary, item: { id: "item-" + id, threadId, runId: null, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: 1, status: "waiting", title: null, startedAt: at, completedAt: at, updatedAt: at, requestId: id, ...waiting } });
  }, { threadId: THREAD, id, kind, summary });
}

/** WCAG contrast of the drawn text (its opacity included) on what is behind it. */
async function contrast(target: Locator) {
  return target.evaluate((el) => {
    const canvas = document.createElement("canvas").getContext("2d", { willReadFrequently: true })!;
    const rgba = (css: string) => { canvas.clearRect(0, 0, 1, 1); canvas.fillStyle = css; canvas.fillRect(0, 0, 1, 1); return [...canvas.getImageData(0, 0, 1, 1).data] as number[]; };
    const over = (top: number[], bottom: number[], alpha: number) => bottom.map((v, i) => top[i]! * alpha + v * (1 - alpha));
    const luminance = ([r, g, b]: number[]) => {
      const f = (v: number) => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; };
      return 0.2126 * f(r!) + 0.7152 * f(g!) + 0.0722 * f(b!);
    };
    const fills: number[][] = [];
    let opacity = 1;
    for (let node: Element | null = el; node; node = node.parentElement) {
      const style = getComputedStyle(node);
      const fill = rgba(style.backgroundColor);
      opacity *= Number(style.opacity);
      if (fill[3]! > 0) fills.push(fill);
      if (fill[3] === 255) break;
    }
    const back = fills.reverse().reduce((below, fill) => over(fill.slice(0, 3), below, fill[3]! / 255), [255, 255, 255]);
    const ink = rgba(getComputedStyle(el).color);
    const a = luminance(over(ink.slice(0, 3), back, (ink[3]! / 255) * opacity)), b = luminance(back);
    return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
  });
}

for (const scheme of ["light", "dark"] as const) {
  test("the empty bot composer offers the next prompt without moving anything (" + scheme + ")", async ({ page }) => {
    await openBot(page, scheme);
    const before = { card: await composer(page).boundingBox(), text: await input(page).boundingBox() };
    await page.evaluate((id) => (window as unknown as { __goat2Fake: Fake }).__goat2Fake.emitPromptSuggestion(id, { text: "Open a pull request with these changes", sourceRunId: "run-done", generatedAt: "2026-12-24T00:00:00Z" }), THREAD);
    const ghost = page.locator('[data-composer-suggestion="true"]');
    await expect(ghost).toContainText("Open a pull request with these changes");
    expect({ card: await composer(page).boundingBox(), text: await input(page).boundingBox() }).toEqual(before);
    expect(await contrast(ghost.locator("span").first())).toBeGreaterThanOrEqual(4.5);
    expect(await contrast(ghost.getByRole("button"))).toBeGreaterThanOrEqual(4.5);
    await shot(page, "bot-suggestion-" + scheme);
    await input(page).focus();
    await page.keyboard.press("Tab");
    await expect(input(page)).toHaveText("Open a pull request with these changes");
    await expect(ghost).toHaveCount(0);
  });

  test("every waiting request stays in the list and a new one keeps the answer being typed (" + scheme + ")", async ({ page }) => {
    await openBot(page, scheme);
    await ask(page, "q-region", "question", "Which environment should get the fix first?");
    await expect(composer(page)).toContainText("Which environment should get the fix first?");
    await expect(page.locator("[data-dock-pending-list]")).toHaveCount(0);
    await input(page).focus();
    await page.keyboard.type("Staging, then the Frankfurt region");
    const typedAt = await input(page).boundingBox();

    await ask(page, "a-tests", "approval", "pnpm test:browser");
    await ask(page, "q-version", "question", "Which version number should the changelog use?");
    await expect(page.locator("[data-dock-pending-row]")).toHaveCount(3);
    await expect(row(page, "q-region")).toHaveAttribute("aria-current", "true");
    await expect(input(page)).toHaveText("Staging, then the Frankfurt region");
    await expect(input(page)).toBeFocused();
    expect(await input(page).boundingBox()).toEqual(typedAt);
    await expect(page.locator("[data-dock-pending-new]")).toHaveCount(2);
    await expect(page.locator("[data-dock-arrival]")).toContainText("Which version number should the changelog use?");
    for (const id of ["q-region", "a-tests", "q-version"]) {
      await expect(row(page, id)).toBeInViewport({ ratio: 1 });
      for (const part of await row(page, id).locator(":scope > span").all()) expect(await contrast(part)).toBeGreaterThanOrEqual(4.5);
    }
    await shot(page, "bot-pending-list-" + scheme);

    const before = (await row(page, "q-version").boundingBox())!;
    await row(page, "a-tests").click();
    await expect(composer(page).getByRole("button", { name: "Approve" })).toBeVisible();
    await expect(page.locator("[data-dock-pending-new]")).toHaveCount(1);
    // The rows keep their place at the sides, and the approval keeps clear of the line above it.
    const after = (await row(page, "q-version").boundingBox())!;
    expect([after.x, after.width]).toEqual([before.x, before.width]);
    const list = (await page.locator("[data-dock-pending]").boundingBox())!;
    const approve = (await composer(page).getByRole("button", { name: "Approve" }).boundingBox())!;
    expect(approve.y - (list.y + list.height)).toBeGreaterThanOrEqual(8);
    await shot(page, "bot-pending-list-approval-" + scheme);
    await page.keyboard.press("End");
    await expect(row(page, "q-version")).toBeFocused();
    await expect(row(page, "q-version")).toHaveAttribute("aria-current", "true");
    await row(page, "q-region").click();
    await expect(input(page)).toHaveText("Staging, then the Frankfurt region");
  });

  test("Not now folds the list and an arrival shows on the cap (" + scheme + ")", async ({ page }) => {
    await openBot(page, scheme);
    await ask(page, "q-region", "question", "Which environment should get the fix first?");
    await page.locator("[data-dock-defer]").click();
    await input(page).focus();
    await page.keyboard.type("Also check the changelog");
    await ask(page, "a-tests", "approval", "pnpm test:browser");
    await expect(page.locator("[data-dock-deferred-cap] [data-dock-pending-new]")).toBeVisible();
    await expect(input(page)).toHaveText("Also check the changelog");
    await shot(page, "bot-pending-folded-" + scheme);
  });

  test("Settings keeps Only my agents (" + scheme + ")", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 860 });
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await page.goto("/?fake=1NEM-1");
    await expect(page.locator('[data-sidebar-row="goat2-local:t-billing"]')).toBeVisible({ timeout: 40_000 });
    await page.getByRole("button", { name: "Account and settings" }).click();
    await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
    await page.getByRole("tab", { name: "Notifications", exact: true }).click();
    const scope = page.locator("#agent-notification-scope");
    await expect(scope).toBeVisible();
    await expect(scope).toContainText("All agents");
    await scope.getByRole("combobox").click();
    await page.getByRole("option", { name: "Only my agents" }).click();
    await expect(scope.getByRole("combobox")).toContainText("Only my agents");
    await scope.evaluate((el) => el.scrollIntoView({ block: "center" }));
    await shot(page, "settings-agent-scope-" + scheme);
  });
}
