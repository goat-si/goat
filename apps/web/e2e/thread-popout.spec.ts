// P15 desktop thread popouts. The popout page (/popout/thread/<id>, its own chunk) draws one thread with compact chrome
// and docks back through the desktop bridge; the main window offers "Pop out thread" in the thread header and in the
// thread menu. The desktop bridge is a stub here: apps/desktop's tests cover the windows themselves.
import { expect, test, type Page } from "@playwright/test";

const SCENE = "1NEM-1";
type PopoutCall = { readonly method: string; readonly ref: unknown };

async function stubDesktop(page: Page) {
  await page.addInitScript(() => {
    const calls: PopoutCall[] = [];
    Object.assign(window, { __popoutCalls: calls });
    const record = (method: string) => (ref?: unknown) => {
      calls.push({ method, ref: ref ?? null });
      return Promise.resolve(method === "open" ? { ok: true, focused: false } : method === "list" ? [] : { closed: true });
    };
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: Object.freeze({
        platform: "darwin",
        // The untrusted base every desktop page gets (preload.cts), then the trusted popout bridge.
        revealWindow: () => Promise.resolve(),
        setNotificationBadge: () => Promise.resolve(),
        openExternal: () => Promise.resolve(true),
        threadPopouts: Object.freeze({ open: record("open"), close: record("close"), dock: record("dock"), list: record("list") }),
      }),
    });
  });
}
const popoutCalls = (page: Page) => page.evaluate(() => (window as unknown as { __popoutCalls: PopoutCall[] }).__popoutCalls);

async function openPopout(page: Page, threadId: string) {
  await page.setViewportSize({ width: 560, height: 760 });
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.goto("/popout/thread/" + encodeURIComponent(threadId) + "?fake=" + SCENE);
}

test("the popout page draws one thread with its breadcrumb, status, timeline and composer, and docks back", async ({ page }, testInfo) => {
  await stubDesktop(page);
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await openPopout(page, "t-auth");
    const popout = page.locator("[data-thread-popout]");
    await expect(popout).toBeVisible();
    await expect(popout.locator("[data-topbar]")).toContainText("Fix flaky auth redirect test");
    await expect(page.locator("[data-thread-popout-status=needsYou]")).toHaveText("Needs you");
    await expect(page.locator("[data-timeline]")).toBeVisible();
    await expect(page.getByLabel("Message", { exact: true })).toBeVisible();
    await expect(page).toHaveTitle("Fix flaky auth redirect test");
    await expect(page.locator("[data-thread-popout-dock]")).toHaveAttribute("aria-label", "Dock back to main window");
    // No workspace around it: no rail, no sidebar, no second thread list.
    await expect(page.locator("[data-rail-col], [data-sidebar-col]")).toHaveCount(0);
    await page.waitForTimeout(300);
    await page.screenshot({ path: testInfo.outputPath("thread-popout-" + scheme + ".png") });
  }
  await page.locator("[data-thread-popout-dock]").click();
  expect(await popoutCalls(page)).toEqual([{ method: "dock", ref: { threadId: "t-auth", machineId: null } }]);
});

test("a popout whose thread is gone says so and offers to close the window", async ({ page }) => {
  await stubDesktop(page);
  await openPopout(page, "t-missing");
  await expect(page.locator("[data-thread-popout-state=unavailable]")).toContainText("This thread is unavailable.");
  await expect(page.getByRole("button", { name: "Close window" })).toBeVisible();
});

test("the main window offers Pop out thread in the thread header and in the thread menu", async ({ page }, testInfo) => {
  await stubDesktop(page);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.goto("/?fake=" + SCENE);
  await page.locator('[data-sidebar-row="goat2-local:t-auth"]').click();
  const headerButton = page.locator("[data-header-actions] [data-thread-pop-out]");
  await expect(headerButton).toHaveAttribute("aria-label", "Pop out thread");
  await headerButton.click();
  await page.locator('[data-sidebar-row="goat2-local:t-auth"]').click({ button: "right" });
  const item = page.getByRole("menuitem", { name: "Pop out thread" });
  await expect(item).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("thread-menu-pop-out.png") });
  await item.click();
  const calls = await popoutCalls(page);
  expect(calls.filter((call) => call.method === "open")).toEqual([
    { method: "open", ref: { threadId: "t-auth", machineId: null } },
    { method: "open", ref: { threadId: "t-auth", machineId: null } },
  ]);
  // At start the main window asks which popouts are open, to take over the outboxes of those that closed (StrictMode
  // runs that effect twice in development).
  expect(calls.filter((call) => call.method === "list").length).toBeGreaterThanOrEqual(1);
});
