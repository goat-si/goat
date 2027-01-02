// discipline-allow: test-no-duplicate-sibling-file goat-apps.real.spec.ts covers what the apps do. This one covers how they look.
// discipline-allow: test-bloat-ratio It reads the colors of two published apps in a real window, which no unit suite can.
// Both public apps in the rail, the sidebar, the right dock and a tab, and GOAT's light or dark mode in each of them.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, type Browser, type Frame } from "@playwright/test";
import { CANVAS, canvasSaved, frameOf, hub, install, localApp, newWindow, NOVEL, openTab, pageIn, ready, shot, test as onHost } from "./support/goatApps.ts";

const test = onHost.extend<{ browserOn: (system: "light" | "dark") => Promise<Browser> }>({
  // Playwright's own light or dark mode would win over GOAT's setting inside the apps, so the browser itself has the system's.
  // Both are set: a Mac can turn dark by itself in the evening.
  browserOn: async ({ playwright, launchOptions }, use) => {
    let browser: Browser | undefined;
    await use(async (system) => browser = await playwright.chromium.launch({ ...launchOptions, args: ["--blink-settings=preferredColorScheme=" + (system === "dark" ? 0 : 1)] }));
    await browser?.close();
  },
});

/** Whether an app is drawn dark, and whether it is still the page that was asked before. */
const look = (frame: Frame) => frame.evaluate(() => {
  const asked = window as Window & { asked?: boolean };
  const isSamePage = asked.asked === true;
  asked.asked = true;
  const clear = (element: Element) => getComputedStyle(element).backgroundColor === "rgba(0, 0, 0, 0)";
  let drawn: Element | null = document.elementFromPoint(3, innerHeight / 2);
  while (drawn && clear(drawn)) drawn = drawn.parentElement;
  const pixel = new OffscreenCanvas(1, 1).getContext("2d")!;
  pixel.fillStyle = getComputedStyle(drawn ?? document.body).backgroundColor;
  pixel.fillRect(0, 0, 1, 1);
  const [red, green, blue] = pixel.getImageData(0, 0, 1, 1).data;
  return { isDark: red! + green! + blue! < 384, isSamePage };
});

for (const system of ["light", "dark"] as const) {
  test("both apps draw in the rail, the sidebar and the right dock, and follow GOAT's mode on a " + system + " system", async ({ browserOn, rig }) => {
    await install(rig, CANVAS, NOVEL);
    const { path } = localApp(rig, "panel", (manifest) => { manifest.ui.sidebar = { mode: "micro_frame", entry: "dist/panel.html" }; });
    writeFileSync(join(path, "dist/panel.html"), "<!doctype html><style>body { background: white } @media (prefers-color-scheme: dark) { body { background: black } }</style>Notes");
    const installed = await rig.rpc("install_local", { path, bundleId: (await rig.rpc("preview_local", { path })).json.bundleId });
    expect(installed.status, JSON.stringify(installed.json)).toBe(200);
    await rig.rpc("pin_rail", { appId: "panel", slot: "sidebar", pinned: true });
    const page = await newWindow(await browserOn(system), rig, { colorScheme: null });
    for (const app of [CANVAS, NOVEL]) {
      await openTab(page, app);
      await shot(page, "tab-" + app.id + "-" + system);
    }
    await hub(page);
    await page.locator('[data-sidebar-app="goat-canvas"]').waitFor();
    await page.locator("[data-goat-apps-sidebar] >> text=GOAT Apps").first().click();
    await page.locator('[data-installed-app="goat-novel"] [data-sidebar-pin]').click();
    await expect(page.locator('[data-installed-app="goat-novel"] [data-sidebar-pin]')).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator('[data-installed-app="goat-canvas"] [data-sidebar-pin]')).toHaveCount(0);
    for (const app of [CANVAS, NOVEL]) {
      await page.getByRole("button", { name: /More & customize rail/ }).click();
      await page.locator('[data-rail-app-pin="' + app.id + '"]').click();
      await expect(page.locator('[data-rail-app-pin="' + app.id + '"]')).toHaveAttribute("aria-pressed", "true");
      await page.keyboard.press("Escape");
      await page.locator('[data-rail-app="' + app.id + '"]').click();
      await ready(await frameOf(page, app), app);
      const inFullTab = page.locator('[data-goat-app-slot="tab"]');
      if (await inFullTab.isVisible()) {
        await page.locator(`[data-goat-app-overflow-trigger="${app.id}"]`).click();
        await page.locator('[data-goat-app-menu-action="open-in-dock"]').click();
      }
      await expect(page.locator('[data-goat-app-slot="right_dock"]')).toBeVisible();
      const drawn = await ready(await frameOf(page, app), app);
      if (app === CANVAS) await canvasSaved(drawn);
      const list = page.locator("[data-sidebar-apps] > button");
      if (await list.getAttribute("aria-expanded") === "false") await list.click();
      await expect(page.locator("[data-sidebar-apps] [data-sidebar-item]").first()).toContainText("창문에 남은 파도");
      await shot(page, "dock-" + app.id + "-" + system);
    }
    // GOAT's setting decides for every open page, whatever the system has, and none of them loads again.
    const inDock = async () => [await frameOf(page, NOVEL), await pageIn(page, ".goat-sidebar-panel iframe")];
    for (const [place, open] of [["dock", inDock], ["tab", async () => [await openTab(page, CANVAS)]]] as const) {
      const pages = await open();
      for (const frame of pages) await look(frame);
      for (const [mode, isDark] of [["Light", false], ["Dark", true], ["System", system === "dark"]] as const) {
        await page.getByRole("button", { name: "Account and settings" }).click();
        await page.getByRole("menuitemradio", { name: mode }).click();
        await page.keyboard.press("Escape");
        for (const frame of pages) await expect.poll(() => look(frame)).toEqual({ isDark, isSamePage: true });
        await shot(page, place + "-goat-" + mode.toLowerCase() + "-on-" + system);
      }
    }
    await page.context().close();
  });
}
