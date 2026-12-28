// Settings shows which machine it changes: calm for this machine, a four-sided frame and an always-visible bar with one
// click back for another machine, a neutral bar for all environments. Real layout in light, dark, Korean and narrow.
import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const out = join(import.meta.dirname, "out");
mkdirSync(out, { recursive: true });

async function openSettings(page: Page, theme: "light" | "dark" = "light", labels = { account: "Account and settings", settings: "Settings" }) {
  await page.addInitScript((mode) => window.localStorage.setItem("goat2:theme", mode), theme);
  await page.goto("/?fake=1");
  await page.waitForFunction(() => "__goat2FakeHost" in window);
  await page.evaluate(() => {
    const host = (window as unknown as {
      __goat2FakeHost: { serveFleetProviders(byNode: unknown, local: unknown): void; showFleetSnapshot(snapshot: unknown): void };
    }).__goat2FakeHost;
    host.serveFleetProviders({}, null);
    const machine = (nodeId: string, name: string, state: string, path?: string) => ({ status: { machine: { nodeId, name }, state, version: "0.0.0+demo", ...(path ? { path } : {}) } });
    host.showFleetSnapshot({ machines: [machine("demo-local", "MacBook Pro", "online"), machine("studio", "Mac Studio", "online", "direct"), machine("mini", "Mac mini", "offline", "direct")] });
  });
  await page.getByRole("button", { name: labels.account }).click();
  await page.getByRole("menuitem", { name: labels.settings, exact: true }).click();
  // The first Settings page of a run waits for the dev server to compile its chunk.
  await expect(page.locator('[data-settings-scope-bar="all"]')).toBeVisible({ timeout: 30_000 });
}

async function pickMachine(page: Page, nodeId: string) {
  await page.locator("[data-settings-scope-trigger]").click();
  await page.locator('[data-settings-scope-option="' + nodeId + '"]').click();
}

for (const theme of ["light", "dark"] as const) {
  test("another machine is framed on four sides, stays named while scrolling, and returns in one click (" + theme + ")", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await openSettings(page, theme);
    const frame = page.locator("[data-settings-scope-frame]");
    const bar = page.locator("[data-settings-scope-bar]");
    await expect(frame).toHaveCSS("border-top-width", "0px");
    await page.screenshot({ path: join(out, "settings-scope-all-" + theme + ".png") });

    await pickMachine(page, "studio");
    await expect(frame).toHaveAttribute("data-settings-scope-frame", "remote");
    await expect(bar).toContainText("Mac Studio");
    const style = await frame.evaluate((el) => {
      const css = getComputedStyle(el);
      const sides = ["top", "right", "bottom", "left"].map((side) =>
        ["width", "style", "color"].map((part) => css.getPropertyValue("border-" + side + "-" + part)).join(" "));
      return { sides, transform: css.transform, filter: css.filter, backdrop: css.backdropFilter, contain: css.contain, animation: css.animationName };
    });
    expect(new Set(style.sides).size).toBe(1);
    expect(style.sides[0]).toMatch(/^2px solid /);
    expect(style).toMatchObject({ transform: "none", filter: "none", backdrop: "none", contain: "none", animation: "none" });
    await page.screenshot({ path: join(out, "settings-scope-remote-" + theme + ".png") });

    const before = await bar.boundingBox();
    const scroller = page.locator("[data-settings-page-scroll]");
    await scroller.evaluate((el) => { el.scrollTop = el.scrollHeight; });
    expect(await scroller.evaluate((el) => el.scrollTop)).toBeGreaterThan(400);
    await expect(page.locator("[data-settings-scope-trigger]")).not.toBeInViewport();
    await expect(bar).toBeInViewport({ ratio: 1 });
    expect(await bar.boundingBox()).toEqual(before);
    await page.screenshot({ path: join(out, "settings-scope-remote-scrolled-" + theme + ".png") });

    await page.getByRole("button", { name: "Switch to this machine (MacBook Pro)" }).click();
    await expect(frame).toHaveAttribute("data-settings-scope-frame", "local");
    await expect(bar).toHaveCount(0);
    await expect(frame).toBeFocused();
    await scroller.evaluate((el) => { el.scrollTop = 0; });
    await expect(page.locator("[data-settings-scope-trigger]")).toHaveText("MacBook ProThis machine");
    await page.screenshot({ path: join(out, "settings-scope-local-" + theme + ".png") });
  });
}

test("the frame leaves on pages and tabs that only change this device", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await openSettings(page);
  await pickMachine(page, "studio");
  const frame = page.locator("[data-settings-scope-frame]");
  await expect(frame).toHaveAttribute("data-settings-scope-frame", "remote");
  await page.locator('[data-settings-tab="shortcuts"]').click();
  await expect(frame).toHaveAttribute("data-settings-scope-frame", "local");
  await expect(page.locator("[data-settings-scope-trigger]")).toHaveCount(0);
  for (const [section, own, other] of [
    ["/settings/memory-storage", ["memory", "storage"], ["archived"]],
    ["/settings/security-system", ["secrets", "agent-approvals", "os-permissions"], ["developer", "about"]],
  ] as const) {
    await page.locator('[data-settings-section="' + section + '"]').click();
    for (const tab of [...own, ...other]) {
      await page.locator('[data-settings-tab="' + tab + '"]').click();
      await expect(page.locator('[data-settings-tab="' + tab + '"]')).toHaveAttribute("aria-selected", "true");
      const follows = (own as readonly string[]).includes(tab);
      await expect(frame, section + " " + tab).toHaveAttribute("data-settings-scope-frame", follows ? "remote" : "local");
      if (!follows) await expect(page.locator("[data-settings-scope-trigger]")).toHaveCount(0);
    }
  }
  await page.locator('[data-settings-section="/settings/providers"]').click();
  await expect(frame).toHaveAttribute("data-settings-scope-frame", "remote");
  await page.locator('[data-settings-section="/settings/appearance"]').click();
  await expect(frame).toHaveAttribute("data-settings-scope-frame", "local");
});

test("a keyboard return leaves a visible focus ring on the frame", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await openSettings(page);
  await pickMachine(page, "studio");
  const back = page.locator("[data-settings-scope-return]");
  await page.locator('[data-settings-tab="general"]').focus();
  await page.keyboard.press("Shift+Tab");
  await expect(back).toBeFocused();
  await page.keyboard.press("Enter");
  const frame = page.locator('[data-settings-scope-frame="local"]');
  await expect(frame).toBeFocused();
  await expect(frame).toHaveCSS("outline-style", "solid");
  await expect(frame).toHaveCSS("outline-width", "2px");
});

test.describe("Korean, narrow window", () => {
  test.use({ locale: "ko-KR" });
  test("the bar wraps without cutting its text or button", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await openSettings(page, "light", { account: "계정 및 설정", settings: "설정" });
    await pickMachine(page, "studio");
    const bar = page.locator('[data-settings-scope-bar="remote"]');
    await expect(bar).toContainText("원격 기기 설정 중: Mac Studio (이 기기 아님)");
    await page.screenshot({ path: join(out, "settings-scope-remote-ko.png") });
    await page.setViewportSize({ width: 640, height: 800 });
    await expect(page.getByRole("button", { name: "이 기기로 전환 (MacBook Pro)" })).toBeInViewport({ ratio: 1 });
    expect(await bar.evaluate((el) => el.scrollWidth - el.clientWidth)).toBe(0);
    await page.screenshot({ path: join(out, "settings-scope-remote-ko-narrow.png") });
  });
});
