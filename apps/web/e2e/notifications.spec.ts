// P5-N: thread notifications in the web app against the fake host (S19's web half; the macOS notification itself is
// checked in GOAT 2 (Dev) on juns-macbook-pro). The browser's Notification is replaced by a recorder, and document.hasFocus
// by a switch, so "looking at another app" is a test step.
import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const out = join(import.meta.dirname, "out");
mkdirSync(out, { recursive: true });

type Note = { title: string; body?: string; tag?: string; closed: boolean };

async function open(page: Page, permission: "granted" | "default" = "granted") {
  await page.addInitScript((initial) => {
    const w = window as unknown as { __notes: unknown[]; __focus: boolean; Notification: unknown };
    w.__notes = [];
    w.__focus = true;
    class RecordedNotification extends EventTarget {
      static permission = initial;
      static requestPermission = async () => { RecordedNotification.permission = "granted"; return "granted"; };
      title: string;
      body?: string;
      tag?: string;
      closed = false;
      constructor(title: string, options?: { body?: string; tag?: string }) {
        super();
        this.title = title;
        this.body = options?.body;
        this.tag = options?.tag;
        w.__notes.push(this);
      }
      close() { this.closed = true; }
    }
    w.Notification = RecordedNotification;
    document.hasFocus = () => w.__focus;
  }, permission);
  await page.setViewportSize({ width: 1600, height: 1000 });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator('[data-sidebar-row="goat2-local:t-billing"]')).toBeVisible();
}

const notes = (page: Page) => page.evaluate(() => ((window as unknown as { __notes: Note[] }).__notes).map((n) => ({ title: n.title, body: n.body, closed: n.closed })));
const lookAway = (page: Page) => page.evaluate(() => { (window as unknown as { __focus: boolean }).__focus = false; });
// A card change as the host sends it (card_changed on every cards subscription).
const card = (page: Page, id: string, patch: Record<string, unknown>) => page.evaluate(([threadId, p]) => {
  const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
  const t = fake.world.threads[threadId as string]!;
  t.card = { ...t.card, ...(p as object), cardSeq: Number(t.card.cardSeq) + 1000 + Math.floor(Math.random() * 1000) };
  for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card: t.card });
}, [id, patch] as const);

async function chooseInSettings(page: Page, trigger: string, option: string) {
  await page.getByRole("combobox", { name: trigger }).click();
  await page.getByRole("option", { name: option, exact: true }).click();
  await expect(page.getByRole("combobox", { name: trigger })).toContainText(option);
}

test("a thread that finishes while the person looks at another app notifies, and the click opens it (results on)", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await page.locator("[data-settings-nav]").getByRole("button", { name: "Notifications" }).click();
  await expect(page.locator('[data-settings-page="notifications"]')).toBeVisible();
  await chooseInSettings(page, "Thread notifications", "Notifications only");
  await chooseInSettings(page, "Thread alerts", "Needs you and results");
  await page.screenshot({ path: join(out, "notifications-settings.png") });

  await lookAway(page);
  await card(page, "t-copy", { status: "running" });
  await card(page, "t-copy", { status: "idle", latestRunCompletedAt: "2026-11-29T08:00:00.000Z" });
  await expect.poll(() => notes(page)).toEqual([{ title: "Thread completed", body: "Update onboarding copy", closed: false }]);

  // The click lands on that thread in thread mode.
  await page.evaluate(() => { (window as unknown as { __notes: EventTarget[] }).__notes[0]!.dispatchEvent(new Event("click")); });
  await expect(page.locator('[data-sidebar-row="goat2-local:t-copy"][aria-current]')).toBeVisible();
  await page.screenshot({ path: join(out, "notifications-opened.png") });
  expect((await notes(page))[0]!.closed).toBe(true);
});

test("out of the box only what needs you notifies, as a banner; the thread on screen stays quiet while the window has focus", async ({ page }) => {
  await open(page);
  // No settings changed: GOAT 2's default is banners for what needs you (owner 2026-11-29; v1 defaulted to off).
  await lookAway(page);
  await card(page, "t-copy", { status: "running" });
  await card(page, "t-copy", { status: "idle", latestRunCompletedAt: "2026-11-29T08:00:00.000Z" });
  await card(page, "t-copy", { status: "needs_you", openAsks: 1, needsYou: { kind: "approval", summary: "Run pnpm test?" } });
  await expect.poll(() => notes(page)).toEqual([{ title: "Approval needed", body: "Run pnpm test? · Update onboarding copy", closed: false }]);
  // Back at the app, looking at t-billing (the scene's open thread): its new ask stays quiet.
  await page.evaluate(() => { (window as unknown as { __focus: boolean }).__focus = true; });
  await card(page, "t-billing", { status: "needs_you", openAsks: 1, needsYou: { kind: "question", summary: "Which plan?" } });
  await page.waitForTimeout(300);
  expect(await notes(page)).toHaveLength(1);
});

test("with permission not given yet, Settings offers Allow notifications for the default banners, then banners show", async ({ page }) => {
  await open(page, "default");
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await page.locator("[data-settings-nav]").getByRole("button", { name: "Notifications" }).click();
  await lookAway(page);
  await card(page, "t-copy", { status: "needs_you", openAsks: 1, needsYou: { kind: "approval", summary: "Run it?" } });
  await page.waitForTimeout(200);
  expect(await notes(page)).toEqual([]);
  await page.evaluate(() => { (window as unknown as { __focus: boolean }).__focus = true; });
  await page.getByRole("button", { name: "Allow notifications", exact: true }).click();
  // Allowed: the row has nothing left to ask and goes away.
  await expect(page.getByRole("button", { name: "Allow notifications", exact: true })).toHaveCount(0);
  await lookAway(page);
  await card(page, "t-billing", { status: "needs_you", openAsks: 1, needsYou: { kind: "question", summary: "Which plan?" } });
  await expect.poll(() => notes(page)).toEqual([{ title: "Input needed", body: "Which plan? · Refactor billing webhooks", closed: false }]);
});

test("the Allow notifications row follows a permission granted elsewhere when the window comes back", async ({ page }) => {
  await open(page, "default");
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await page.locator("[data-settings-nav]").getByRole("button", { name: "Notifications" }).click();
  await expect(page.getByRole("button", { name: "Allow notifications", exact: true })).toBeVisible();
  // Granted in system settings while the app was in the background.
  await page.evaluate(() => {
    (window as unknown as { Notification: { permission: string } }).Notification.permission = "granted";
    window.dispatchEvent(new Event("focus"));
  });
  await expect(page.getByRole("button", { name: "Allow notifications", exact: true })).toHaveCount(0);
});

test("with the window hidden (no animation frames), the open thread's ask still notifies and the badge follows (S19 FAIL @ 55e2476)", async ({ page }) => {
  await open(page);
  // Chromium runs no animation frames for a hidden or covered window: from here none run, as S19 had it with Finder in
  // front or the app hidden. The open thread (t-billing) is the one that asks, as in S19.
  await page.evaluate(() => {
    window.requestAnimationFrame = () => 0;
    (window as unknown as { __focus: boolean }).__focus = false;
  });
  const before = await page.evaluate(() => document.querySelector<HTMLLinkElement>('link[rel="icon"]')?.href ?? "");
  await card(page, "t-billing", { status: "needs_you", openAsks: 1, needsYou: { kind: "question", summary: "Which plan?" } });
  await expect.poll(() => notes(page)).toEqual([{ title: "Input needed", body: "Which plan? · Refactor billing webhooks", closed: false }]);
  // The badge (in a browser, the favicon) changed without an animation frame.
  await expect.poll(() => page.evaluate(() => document.querySelector<HTMLLinkElement>('link[rel="icon"]')?.href ?? "")).not.toBe(before);
});
