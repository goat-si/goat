// GOAT Artifacts P1-D (docs/design/artifacts-p1d.md): the Artifacts surface end to end on the demo host's "artifacts"
// scene: rail -> list -> open (in the page's right side panel, ART-UX) -> version switch -> diff -> restore as a new
// version -> another machine's artifact -> save a live visual as an artifact, with no CSP violation anywhere and the frame
// refusing to be embedded elsewhere; ART-UX adds the timeline's artifact chips and the steady machine list.
// The demo render route (vite.config.ts) sends the same frame headers as goat2-host's /api/artifacts/render route.
import { expect, test, type Page } from "@playwright/test";

const SHOTS = "e2e/.results/artifacts";

/** CSP violations that touch an artifact frame: reported inside one (its URL) or naming its URL. The chat view has an
 * unrelated "Framing ''" report from before this lane (scene v1-rich-blocks shows it too), so it is not counted here. */
function trackCsp(page: Page): string[] {
  const violations: string[] = [];
  page.on("console", (message) => {
    const text = message.text();
    const where = message.location().url;
    if (!/Content Security Policy|Refused to (frame|load|execute|apply)/i.test(text)) return;
    if (/artifact-render/.test(where) || /artifact-render/.test(text)) violations.push(text + " @ " + where);
  });
  return violations;
}

/** The timeline is virtualized: scroll it up from the end until the locator's row is drawn. */
async function scrollTimelineTo(page: Page, selector: string) {
  const timeline = page.locator("[data-timeline]").first();
  await timeline.hover();
  for (let i = 0; i < 40 && (await page.locator(selector).count()) === 0; i += 1) {
    await page.mouse.wheel(0, -500);
    await page.waitForTimeout(80);
  }
}

/** Opens a finished thread from the sidebar's settled shelf. */
async function openSettledThread(page: Page, key: string) {
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-thread-item="' + key + '"]').first().click();
}

async function open(page: Page) {
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=artifacts");
}

test("rail, list, open, versions, diff, restore and another machine's artifact", async ({ page }) => {
  const violations = trackCsp(page);
  await open(page);
  const railItem = page.locator('[data-rail-dest="artifacts"] [role="button"], [data-rail-dest="artifacts"] button, [data-rail-dest="artifacts"] .artifact-rail-item').first();
  await expect(railItem).toBeVisible();
  await railItem.click();

  const sidebar = page.locator("[data-artifacts-sidebar]");
  await expect(sidebar).toContainText("Sidebar flicker report");
  await expect(sidebar).toContainText("Release checklist");
  await expect(sidebar).toContainText("Mac Studio");
  await expect(sidebar).toContainText("Fleet load dashboard");
  await expect(page.locator("[data-artifact-title]")).toHaveText("Fleet load dashboard");

  await sidebar.getByRole("button", { name: /Sidebar flicker report/ }).click();
  const viewer = page.locator("[data-artifact-viewer]");
  await expect(viewer.locator("[data-artifact-title]")).toHaveText("Sidebar flicker report");
  const shown = viewer.locator('iframe[data-artifact-frame][data-shown="true"]');
  await expect(shown).toHaveAttribute("sandbox", "allow-scripts allow-forms");
  await expect(shown.contentFrame().locator("#t")).toHaveText("Sidebar flicker report v3");
  await page.waitForTimeout(300);
  await page.emulateMedia({ colorScheme: "light" });
  await page.screenshot({ path: SHOTS + "-open-light.png" });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.waitForTimeout(300);
  await page.screenshot({ path: SHOTS + "-open-dark.png" });
  await page.emulateMedia({ colorScheme: "light" });

  // Version switch: v2 loads in a hidden frame and replaces v3 once it has loaded.
  await viewer.locator("[data-artifact-version-picker]").selectOption("2");
  await expect(viewer.locator('iframe[data-artifact-frame][data-shown="true"][data-artifact-version="2"]').contentFrame().locator("#t")).toHaveText("Sidebar flicker report");
  await expect(viewer.locator("iframe[data-artifact-frame]")).toHaveCount(1);

  await viewer.locator('[data-artifact-tab="code"]').click();
  await expect(viewer.locator("[data-artifact-text]")).toContainText("Keyed by thread id");
  await viewer.locator('[data-artifact-tab="diff"]').click();
  await expect(viewer.locator("[data-artifact-diff-summary]")).toContainText("v1 → v2");
  await expect(viewer.locator('[data-artifact-diff] tr[data-diff="added"]').first()).toBeVisible();
  await page.screenshot({ path: SHOTS + "-diff-light.png" });

  // Restore v2 as v4: history stays, the new latest has v2's text.
  const restore = viewer.locator("[data-artifact-restore]");
  await expect(restore).toHaveText("Restore as v4");
  await restore.click();
  await expect(viewer.locator("[data-artifact-notice]")).toHaveText("Restored v2 as v4.");
  await expect(viewer.locator("[data-artifact-version-picker]")).toHaveValue("4");
  await expect(viewer.locator("[data-artifact-version-picker] option")).toHaveCount(4);
  await expect(viewer.locator("[data-artifact-restore]")).toHaveCount(0);
  await viewer.locator('[data-artifact-tab="preview"]').click();
  await expect(viewer.locator('iframe[data-artifact-frame][data-shown="true"]').contentFrame().locator("#t")).toHaveText("Sidebar flicker report");
  await expect(sidebar.locator("[data-artifact-row]").filter({ hasText: "Sidebar flicker report" })).toContainText("v4");

  // Another machine's artifact opens through the connected host.
  await sidebar.getByRole("button", { name: /Fleet load dashboard/ }).click();
  await expect(viewer.locator("[data-artifact-machine]")).toHaveText("Mac Studio");
  await expect(viewer.locator('iframe[data-artifact-frame][data-shown="true"]').contentFrame().locator("#t")).toHaveText("Fleet load dashboard");

  // A non-frame kind draws with the chat renderer.
  await sidebar.getByRole("button", { name: /Release checklist/ }).click();
  await expect(viewer.locator("[data-artifact-text]")).toContainText("Announce");
  await page.emulateMedia({ colorScheme: "dark" });
  await page.waitForTimeout(300);
  await page.screenshot({ path: SHOTS + "-markdown-dark.png" });

  expect(violations).toEqual([]);
});

test("a live visual opens its full-screen dialog on demand", async ({ page }) => {
  await open(page);
  const visual = page.locator('[data-timeline] [data-live-visual="true"]').first();
  await visual.scrollIntoViewIfNeeded();
  await visual.hover();
  await visual.getByRole("button", { name: "Open full screen" }).click();
  const dialog = page.getByRole("dialog").filter({ has: page.locator("iframe") });
  await expect(dialog.locator("iframe")).toHaveCSS("opacity", "1");
  await dialog.getByRole("button", { name: "Close", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(visual).toBeVisible();
});

test("a live visual is saved as an artifact in one click and opens in the side panel", async ({ page }) => {
  const violations = trackCsp(page);
  await open(page);
  const visual = page.locator('[data-timeline] [data-live-visual="true"]').first();
  await visual.scrollIntoViewIfNeeded();
  await visual.hover();
  const save = visual.locator("[data-save-artifact]");
  await expect(save).toHaveAttribute("data-save-artifact", "idle");
  await save.click();
  await expect(save).toHaveAttribute("data-save-artifact", "saved");
  await page.screenshot({ path: SHOTS + "-saved-light.png" });
  // ART-UX: the saved visual gets a chip under it, and the toast's Open shows it in the thread's right panel.
  const savedChip = visual.locator("[data-saved-artifact-chip] [data-artifact-chip]");
  await expect(savedChip.locator("[data-artifact-chip-status]")).toHaveText("Saved");
  await page.getByRole("button", { name: "Open", exact: true }).click();
  const viewer = page.locator('[data-right-panel="artifact"] [data-artifact-viewer]');
  await expect(viewer.locator("[data-artifact-title]")).toHaveText(/./);
  await expect(viewer.locator('iframe[data-artifact-frame][data-shown="true"]').contentFrame().locator(".card h3")).toHaveText("Sidebar rows");
  expect(violations).toEqual([]);
});

test("the frame refuses to be embedded by any page but its own shell", async ({ page, baseURL }) => {
  await open(page);
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await page.locator("[data-artifacts-sidebar]").getByRole("button", { name: /Sidebar flicker report/ }).click();
  const frame = page.locator('iframe[data-artifact-frame][data-shown="true"]');
  await expect(frame.contentFrame().locator("#t")).toHaveText("Sidebar flicker report v3");
  const src = new URL((await frame.getAttribute("src")) ?? "", baseURL).toString();

  const evil = await page.context().newPage();
  await evil.route("https://evil.example/**", (route) => route.fulfill({
    contentType: "text/html",
    body: '<!doctype html><iframe id="f" src="' + src.replace(/"/g, "&quot;") + '"></iframe>',
  }));
  await evil.goto("https://evil.example/");
  // Blocked by frame-ancestors: Chromium swaps the frame for its error page, so the artifact never runs there.
  await expect.poll(() => evil.frames().find((f) => f !== evil.mainFrame())?.url() ?? "", { timeout: 10_000 }).toMatch(/^chrome-error:/);
  await expect(evil.frameLocator("#f").locator("#t")).toHaveCount(0);
  await evil.close();
});

test("a project's Artifacts (N) row in the thread sidebar opens an artifact in the right panel", async ({ page }) => {
  const violations = trackCsp(page);
  await open(page);
  await page.locator("[data-sidebar-organize-trigger]").click();
  await page.locator('[data-organize-section="group-by"]').click();
  await page.locator('[data-organize-group="project"]').click();
  await page.keyboard.press("Escape");
  const row = page.locator("[data-project-artifacts]").filter({ hasText: "Artifacts (2)" }).first();
  await expect(row).toBeVisible();
  await row.locator("[data-project-artifacts-toggle]").click();
  await row.getByRole("button", { name: /Sidebar flicker report/ }).click();
  const panel = page.locator('[data-right-panel="artifact"]');
  await expect(panel.locator("[data-artifact-title]")).toHaveText("Sidebar flicker report");
  await expect(panel.locator('iframe[data-artifact-frame][data-shown="true"]').contentFrame().locator("#t")).toHaveText("Sidebar flicker report v3");
  // Beside a chat the artifact stays a side panel: capped, resizable and with Maximize (owner 2026-12-09).
  const sideShell = page.locator('[data-preview-panel-mode="inline"]').filter({ has: panel });
  await expect(sideShell).toHaveAttribute("data-preview-panel-maximized", "false");
  await expect(sideShell.locator("[data-resize-handle]")).toHaveCount(1);
  await expect(sideShell.getByRole("button", { name: "Maximize panel" })).toBeVisible();
  expect((await sideShell.boundingBox())!.width).toBeLessThan(1440 / 2);
  await page.waitForTimeout(300);
  await page.screenshot({ path: SHOTS + "-panel-light.png" });
  expect(violations).toEqual([]);
});

// ART-UX (owner 2026-12-08): a turn that created and then updated an artifact shows one chip under its answer; the chip
// opens that version in the thread's right panel. A chip in a thread on another machine opens that machine's artifact
// through the connected host, and a machine that cannot be reached shows "offline" in the tab, never a blank panel.
test("an artifact chip under a turn opens that version in the thread's right panel", async ({ page }) => {
  const violations = trackCsp(page);
  await open(page);
  await openSettledThread(page, "goat2-local:t-art-report");
  await scrollTimelineTo(page, "[data-turn-artifact-cards]");
  const chips = page.locator("[data-turn-artifact-cards] [data-artifact-chip]");
  await expect(chips).toHaveCount(1);
  const chip = chips.first();
  await chip.scrollIntoViewIfNeeded();
  await expect(chip.locator("[data-artifact-chip-title]")).toHaveText("Sidebar flicker report");
  await expect(chip.locator("[data-artifact-chip-detail]")).toHaveText("HTML page · v2 · now v3");
  await expect(chip.locator("[data-artifact-chip-status]")).toHaveText("Created");
  await page.emulateMedia({ colorScheme: "light" });
  await page.screenshot({ path: SHOTS + "-chip-light.png" });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.waitForTimeout(300);
  await page.screenshot({ path: SHOTS + "-chip-dark.png" });
  await page.emulateMedia({ colorScheme: "light" });
  await chip.click();
  const panel = page.locator('[data-right-panel="artifact"]');
  await expect(panel.locator("[data-artifact-title]")).toHaveText("Sidebar flicker report");
  await expect(panel.locator("[data-artifact-version-picker]")).toHaveValue("2");
  await expect(panel.locator('iframe[data-artifact-frame][data-shown="true"][data-artifact-version="2"]').contentFrame().locator("#t")).toHaveText("Sidebar flicker report");
  await page.waitForTimeout(300);
  await page.screenshot({ path: SHOTS + "-chip-panel-light.png" });
  expect(violations).toEqual([]);
});

// Beside the chat the panel is narrow (a 1024px window leaves it under 400px): the artifact header keeps its title, never
// runs past the panel, and moves the secondary actions into More instead of squeezing the title out.
test("a narrow thread panel keeps the artifact title and reaches every action from More", async ({ page }) => {
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.setViewportSize({ width: 1024, height: 768 });
  await page.goto("/?fake=artifacts");
  await openSettledThread(page, "goat2-local:t-art-report");
  await scrollTimelineTo(page, "[data-turn-artifact-cards]");
  const chip = page.locator("[data-turn-artifact-cards] [data-artifact-chip]").first();
  await chip.scrollIntoViewIfNeeded();
  await chip.click();
  const panel = page.locator('[data-right-panel="artifact"]');
  await expect(panel.locator("[data-artifact-title]")).toHaveText("Sidebar flicker report");
  const layout = await panel.evaluate((root) => {
    const edge = root.getBoundingClientRect().right;
    const header = root.querySelector(".artifact-viewer-title-row");
    const shown = (el: Element) => el.getBoundingClientRect().width > 0;
    return {
      title: root.querySelector("[data-artifact-title]")?.getBoundingClientRect().width ?? 0,
      segments: [...root.querySelectorAll("[data-artifact-tab]")].map((segment) => Math.round(segment.getBoundingClientRect().height)),
      past: [...(header?.querySelectorAll("button, summary, select") ?? [])].filter((el) => shown(el) && el.getBoundingClientRect().right > edge + 0.5).length,
    };
  });
  expect(layout.title).toBeGreaterThanOrEqual(48);
  for (const height of layout.segments) expect(height).toBeLessThanOrEqual(26);
  expect(layout.past).toBe(0);
  await panel.locator(".artifact-viewer-title-row .artifact-actions-menu summary").click();
  for (const name of ["Star", "Copy source", "Download"]) await expect(panel.getByRole("button", { name, exact: true })).toBeInViewport({ ratio: 1 });
});

test("a chip in another machine's thread opens its artifact through the host, and says when that machine is offline", async ({ page }) => {
  const violations = trackCsp(page);
  await open(page);
  await openSettledThread(page, "studio-node:t-studio-dash");
  await scrollTimelineTo(page, "[data-turn-artifact-cards]");
  const chip = page.locator("[data-turn-artifact-cards] [data-artifact-chip]").first();
  await expect(chip.locator("[data-artifact-chip-title]")).toHaveText("Fleet load dashboard");
  await expect(chip.locator("[data-artifact-chip-detail]")).toHaveText("HTML page · v1 · Mac Studio");
  await chip.click();
  const panel = page.locator('[data-right-panel="artifact"]');
  await expect(panel.locator("[data-artifact-machine]")).toHaveText("Mac Studio");
  await expect(panel.locator('iframe[data-artifact-frame][data-shown="true"]').contentFrame().locator("#t")).toHaveText("Fleet load dashboard");

  // Mac Studio goes away: the host answers remote_unreachable and the fleet lists it offline.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { artifactsStore: { setMachineAnswer(nodeId: string, a: { unreachable: boolean }): void }; showFleetSnapshot(s: unknown): void } }).__goat2Fake;
    fake.artifactsStore.setMachineAnswer("studio-node", { unreachable: true });
    fake.showFleetSnapshot({ machines: [
      { status: { machine: { nodeId: "demo-local", name: "This Mac" }, state: "online" }, cached: false },
      { status: { machine: { nodeId: "studio-node", name: "Mac Studio" }, state: "offline", path: "relay", lastSeenAt: "2026-11-28T15:00:00Z" }, cached: true },
    ] });
  });
  await expect(chip.locator("[data-artifact-chip-status]")).toHaveText("Offline");
  await panel.locator('[data-artifact-tab="code"]').click();
  await expect(panel.locator("[data-artifact-offline]")).toContainText("Mac Studio is offline");
  await page.screenshot({ path: SHOTS + "-offline-light.png" });
  expect(violations).toEqual([]);
});

// Owner 2026-12-09: the Artifacts page has no chat column, so an open artifact fills the whole main area (no empty well
// beside it, no side-panel width cap, resize handle or Maximize); closing its last tab brings the empty well back.
test("the Artifacts page shows an open artifact across its whole main area", async ({ page }) => {
  await open(page);
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  const well = page.locator("[data-artifacts-recent]");
  await expect(page.locator("[data-artifact-title]")).toHaveText("Fleet load dashboard");
  const row = page.locator("[data-artifacts-page-row]");
  const rowWidth = (await row.boundingBox())!.width;

  await page.locator("[data-artifacts-sidebar]").getByRole("button", { name: /Release checklist/ }).click({ modifiers: ["ControlOrMeta"] }); // a new tab (owner 2026-12-11: a plain click replaces)
  const panel = page.locator('[data-artifacts-page-panel] [data-right-panel="artifact"]');
  await expect(panel.locator("[data-artifact-title]")).toHaveText("Release checklist");
  await expect(page.locator("[data-artifacts-sidebar] [data-artifact-row][aria-current='true']")).toContainText("Release checklist");
  await expect(well).toHaveCount(0);
  const shell = page.locator('[data-artifacts-page-panel] [data-preview-panel-mode="inline"]');
  await expect.poll(async () => Math.round((await shell.boundingBox())!.width)).toBe(Math.round(rowWidth));
  await expect(shell.locator("[data-resize-handle]")).toHaveCount(0);
  await expect(shell.getByRole("button", { name: "Maximize panel" })).toHaveCount(0);
  await expect(shell.getByRole("button", { name: "Restore panel size" })).toHaveCount(0);
  await page.screenshot({ path: SHOTS + "-page-panel-light.png" });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.waitForTimeout(300);
  await page.screenshot({ path: SHOTS + "-page-panel-dark.png" });
  await page.emulateMedia({ colorScheme: "light" });

  // Cmd/Ctrl-click opens a second artifact as another tab of the same full-width panel.
  await page.locator("[data-artifacts-sidebar]").getByRole("button", { name: /Sidebar flicker report/ }).click({ modifiers: ["ControlOrMeta"] });
  await expect(panel.locator("[data-artifact-title]")).toHaveText("Sidebar flicker report");
  await expect(shell.locator("[data-right-panel-tab]")).toHaveCount(3);
  await expect.poll(async () => Math.round((await shell.boundingBox())!.width)).toBe(Math.round(rowWidth));

  // A narrow window keeps the page's panel inline and full width (a thread's panel becomes a sheet there).
  await page.setViewportSize({ width: 900, height: 800 });
  await expect(page.locator('[data-preview-panel-mode="sheet"]')).toHaveCount(0);
  await expect.poll(async () => Math.round((await shell.boundingBox())!.width) - Math.round((await row.boundingBox())!.width)).toBe(0);
  await page.screenshot({ path: SHOTS + "-page-panel-narrow.png" });
  await page.setViewportSize({ width: 1440, height: 900 });

  // Closing every tab returns to the empty well across the main area.
  // The tab's close button is aria-hidden (the tab itself takes the keyboard), so it is found by its label.
  for (const title of ["Sidebar flicker report", "Release checklist"]) {
    const tab = shell.locator("[data-right-panel-tab]").filter({ hasText: title });
    await tab.hover();
    await tab.locator('button[aria-label="Close ' + title + '"]').click();
  }
  await page.getByRole("button", { name: "Close artifact" }).click();
  await expect(well).toBeVisible();
  await expect(page.locator("[data-artifacts-page-panel] [data-right-panel-tabbar]")).toHaveCount(0);
});

// ART-UX item 5: machines answer at different times (one never) while the fleet flips two of them offline and back.
// An unreachable machine stays out of the steady list until the Machine filter picks it: then its offline state and
// Retry show instead of an empty list.
test("filtering to an unreachable machine shows its offline state and Try again", async ({ page }) => {
  await page.goto("/?fake=artifacts-fleet");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await expect(page.locator('[data-artifact-machine-group="fleet-g"]')).toHaveCount(0);
  await page.getByRole("button", { name: "Filters", exact: true }).click();
  await page.getByLabel("Machine", { exact: true }).selectOption("fleet-g");
  const section = page.locator('[data-artifact-machine-group="fleet-g"]');
  await expect(section).toHaveAttribute("data-artifact-machine-status", "unavailable", { timeout: 10_000 });
  await expect(section.getByRole("alert")).toContainText("unreachable");
  await expect(section.getByRole("button", { name: "Try again", exact: true })).toBeVisible();
});

// The list keeps one order, never removes a machine it showed, never re-renders a machine whose list did not change,
// and the footer counts the machines that answered.
test("the Artifacts page's machine list stays steady while machines answer", async ({ page }) => {
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=artifacts-fleet");
  await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click();
  await expect(page.locator("[data-artifacts-sidebar]")).toBeVisible();
  await page.evaluate(() => {
    const scroll = document.querySelector("[data-artifacts-sidebar] .artifact-list-scroll")!;
    const log = { orders: [] as string[][], removed: [] as string[], innerMutations: {} as Record<string, number> };
    (window as unknown as { __flicker: typeof log }).__flicker = log;
    const order = () => [...scroll.querySelectorAll("[data-artifact-machine-group]")].map((el) => el.getAttribute("data-artifact-machine-group")!);
    log.orders.push(order());
    new MutationObserver((records) => {
      for (const record of records) {
        for (const node of record.removedNodes) {
          if (node instanceof Element && node.hasAttribute("data-artifact-machine-group")) log.removed.push(node.getAttribute("data-artifact-machine-group")!);
        }
        const section = (record.target instanceof Element ? record.target : record.target.parentElement)?.closest("[data-artifact-machine-group]");
        if (section && section.getAttribute("data-artifact-machine-status") === "ready" && record.target !== section) {
          const key = section.getAttribute("data-artifact-machine-group")!;
          log.innerMutations[key] = (log.innerMutations[key] ?? 0) + 1;
        }
      }
      log.orders.push(order());
    }).observe(scroll, { childList: true, subtree: true, characterData: true, attributes: true, attributeFilter: ["data-artifact-machine-status"] });
  });
  const flip = (offline: string[]) => page.evaluate((ids) => {
    const fake = (window as unknown as { __goat2Fake: { showFleetSnapshot(s: unknown): void } }).__goat2Fake;
    const names: Array<[string, string]> = [["fleet-a", "Atlas"], ["fleet-b", "Birch"], ["fleet-c", "Cedar"], ["fleet-d", "Dune"], ["fleet-e", "Elm"], ["fleet-f", "Fjord"], ["fleet-g", "Grove"]];
    fake.showFleetSnapshot({ machines: [
      { status: { machine: { nodeId: "demo-local", name: "This Mac" }, state: "online" }, cached: false },
      ...names.map(([nodeId, name]) => ({ status: { machine: { nodeId, name }, state: ids.includes(nodeId) ? "offline" : "online", path: "relay" }, cached: ids.includes(nodeId) })),
    ] });
  }, offline);
  await page.waitForTimeout(250);
  await flip(["fleet-b", "fleet-e"]);
  await page.waitForTimeout(500);
  await flip([]);
  await page.waitForTimeout(400);
  await flip(["fleet-c"]);
  const footer = page.locator("[data-artifacts-machines-footer] [data-connect-hub-status]");
  await expect(footer).toHaveText("7/8", { timeout: 10_000 });
  await flip([]);
  await page.waitForTimeout(300);
  const log = await page.evaluate(() => (window as unknown as { __flicker: { orders: string[][]; removed: string[]; innerMutations: Record<string, number> } }).__flicker);
  const fixed = ["local", "fleet-a", "fleet-b", "fleet-c", "fleet-d", "fleet-e", "fleet-f", "fleet-g"];
  // Machines with artifacts, in the fixed order; empty and unreachable ones stay out of the list (the footer counts them).
  expect(log.orders.at(-1)).toEqual(["local", "fleet-a", "fleet-b", "fleet-d", "fleet-f"]);
  for (const order of log.orders) expect(order).toEqual(fixed.filter((key) => order.includes(key)));
  expect(log.removed).toEqual([]);
  expect(log.innerMutations).toEqual({});
  await page.screenshot({ path: SHOTS + "-fleet-light.png" });
});
