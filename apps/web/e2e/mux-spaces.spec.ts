// GOAT View Multiplexer (Part 7 P1-26, MUX-2) on the demo host: a sidebar thread dragged over the open thread's
// composer highlights the composer only (Composer-First Drop Precedence), dragged to the stage's right edge it previews
// a split, and dropped there it makes a Space listed under SPACES. Cmd/Ctrl+Shift+Enter zooms a pane without unmounting
// its sibling. GOAT2_MUX_SHOT_DIR=<dir> keeps the screenshots for the PR.
import { expect, test, type Page } from "@playwright/test";

const SHOT_DIR = process.env.GOAT2_MUX_SHOT_DIR;

async function shot(page: Page, name: string) {
  await page.screenshot({ path: SHOT_DIR ? SHOT_DIR + "/" + name + ".png" : test.info().outputPath(name + ".png") });
}

for (const scheme of ["light", "dark"] as const) test(scheme + ": drag a thread to make a Space, composer first, zoom keeps panes mounted", async ({ page }) => {
  await page.emulateMedia({ colorScheme: scheme });
  const consoleErrors: string[] = [];
  page.on("console", (message) => { if (message.type() === "error") consoleErrors.push(message.text()); });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  const stage = page.locator("[data-mux-stage]");
  await expect(stage).toBeVisible();
  await expect(page.locator("[data-sidebar-quick-terminal]")).toBeVisible();
  await expect(page.locator("[data-sidebar-spaces]")).toHaveCount(0);
  const row = page.locator('[data-sidebar-row="goat2-local:t-auth"][data-testid=sidebar-row-card]');
  await expect(row).toBeVisible();
  const rowBox = (await row.boundingBox())!;
  const stageBox = (await stage.boundingBox())!;

  await page.mouse.move(rowBox.x + 60, rowBox.y + rowBox.height / 2);
  await page.mouse.down();
  await page.mouse.move(rowBox.x + 90, rowBox.y + rowBox.height / 2 + 12, { steps: 4 });

  const composer = stage.locator("[data-chat-composer-drop-target]").first();
  const composerBox = (await composer.boundingBox())!;
  await page.mouse.move(composerBox.x + composerBox.width / 2, composerBox.y + composerBox.height / 2, { steps: 12 });
  await expect(stage).toHaveAttribute("data-drag-over-composer", "single");
  expect(await stage.getAttribute("data-pending-split")).toBeNull();
  await expect(page.locator("[data-mux-drop-preview]")).toHaveCount(0);
  if (scheme === "light") await shot(page, "mux-composer-first");

  await page.mouse.move(stageBox.x + stageBox.width - 30, stageBox.y + stageBox.height * 0.3, { steps: 12 });
  await expect(stage).toHaveAttribute("data-pending-split", "single:right");
  expect(await stage.getAttribute("data-drag-over-composer")).toBeNull();
  await expect(page.locator("[data-mux-drop-preview]")).toBeVisible();
  if (scheme === "light") await shot(page, "mux-split-preview");
  await page.mouse.up();

  const panes = page.locator("[data-mux-pane-id]");
  await expect(panes).toHaveCount(2);
  await expect(page.locator("[data-sidebar-spaces] [data-space-row]")).toHaveCount(1);
  await page.waitForTimeout(700);
  await shot(page, "mux-space-" + scheme);

  const first = panes.nth(0);
  const second = panes.nth(1);
  await first.locator(".goat-mux-pane-title").click();
  await page.keyboard.press("ControlOrMeta+Shift+Enter");
  await expect(page.locator("[data-mux-zoom-pill]")).toBeVisible();
  await expect(second).toBeHidden();
  expect(await second.getAttribute("inert")).not.toBeNull();
  if (scheme === "light") await shot(page, "mux-zoomed");
  await page.keyboard.press("ControlOrMeta+Shift+Enter");
  await expect(second).toBeVisible();
  await expect(panes).toHaveCount(2);
  expect(consoleErrors.filter((text) => /NaN|invalid value/i.test(text))).toEqual([]);
});

async function expectStandalone(page: Page) {
  const stage = page.locator("[data-mux-stage]");
  await expect(stage).toHaveAttribute("data-mux-pane-kind", "terminal");
  await expect(stage.locator("[data-terminal-ux=live] canvas")).toBeVisible();
  await expect(stage.locator("[data-mux-split], [data-chat-column], [data-chat-composer-drop-target]")).toHaveCount(0);
  await expect(page.locator("[data-terminal-owner=drawer]:visible")).toHaveCount(0);
  await expect(stage.getByRole("button", { name: "Move terminal to drawer" })).toHaveCount(0);
  await expect(page.locator("[data-terminal-drawer-toggle]")).toHaveAttribute("aria-pressed", "false");
}

for (const scheme of ["light", "dark"] as const) test(scheme + ": New terminal fills the stage and its sidebar row reopens the same PTY", async ({ page }) => {
  await page.emulateMedia({ colorScheme: scheme });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  const terminalsBar = page.locator("[data-sidebar-terminals] .goat-mux-terminals-bar");
  await expect(terminalsBar).toHaveText("Terminals (0)");
  await page.locator("[data-sidebar-quick-terminal]").click();
  await expectStandalone(page);
  await expect(page.locator("[data-mux-pane-id]")).toHaveCount(1);
  await expect(page.locator("[data-sidebar-spaces]")).toHaveCount(0);
  await expect(terminalsBar).toHaveText("Terminals (1)");
  await expect(page.locator("[data-terminal-owner=drawer] canvas")).toHaveCount(0);
  if (await terminalsBar.getAttribute("aria-expanded") === "false") await terminalsBar.click();
  const row = page.locator("[data-terminal-row]");
  await expect(row).toBeVisible();
  const label = row.locator(".goat-mux-row-label");
  expect(await label.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  const [first] = await terminalsOf(page);
  await page.mouse.move(0, 0);
  await page.evaluate(() => document.fonts.ready);
  await shot(page, "standalone-" + scheme);
  await page.locator("[data-open-chat]").click();
  await expect(page.locator("[data-mux-pane-id]")).toHaveCount(0);
  await expect(terminalsBar).toHaveText("Terminals (1)");
  await row.click();
  await expectStandalone(page);
  expect(await terminalsOf(page)).toEqual([first]);
  const dialog = page.getByRole("alertdialog", { name: 'Close terminal "Demo Terminal"?' });
  await page.locator("[data-single-close]").click();
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expectStandalone(page);
  await page.locator("[data-single-restart]").click();
  await dialog.getByRole("button", { name: "Confirm" }).click();
  // The fake host retains closed PTYs in snapshot(), with live=false.
  await expect.poll(async () => (await terminalsOf(page)).map((item) => item.live)).toEqual([false, true]);
  await expect(terminalsBar).toHaveText("Terminals (1)");
  await expect(page.locator('[data-terminal-row="' + first!.terminalId + '"]')).toHaveCount(0);
  await expectStandalone(page);
  await page.locator("[data-single-close]").click();
  await dialog.getByRole("button", { name: "Confirm" }).click();
  await expect(page.locator("[data-mux-stage] [data-chat-composer-drop-target]").first()).toBeVisible();
  await expect(terminalsBar).toHaveText("Terminals (0)");
});

for (const entry of ["composer", "shortcut", "sidebar"] as const) test("New chat opens a standalone terminal via " + entry + " and a narrow screen keeps it single", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/?fake=1NEM-1");
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click();
  await expect(page.locator("[data-composer-open-terminal]")).toBeEnabled();
  if (entry === "shortcut") await page.keyboard.press("ControlOrMeta+J");
  else await page.locator(entry === "composer" ? "[data-composer-open-terminal]" : "[data-sidebar-quick-terminal]").click();
  await expectStandalone(page);
  await page.setViewportSize({ width: 680, height: 800 });
  await expectStandalone(page);
  await page.keyboard.press("ControlOrMeta+J");
  await expect(page.locator("[data-chat-composer-drop-target]").first()).toBeVisible();
  await page.keyboard.press("ControlOrMeta+Alt+T");
  await expectStandalone(page);
});

test("reconnecting standalone terminals keep the running process on cancelled close and restart", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.locator("[data-sidebar-quick-terminal]").click();
  await expectStandalone(page);
  const [first] = await terminalsOf(page);
  await endTerminal(page, first!.terminalId, "core_disconnected");
  const retry = page.locator("[data-terminal-retry]");
  await expect(retry).toBeVisible();
  for (const control of ["[data-single-close]", "[data-single-restart]"]) {
    await page.locator(control).click();
    await page.getByRole("alertdialog").getByRole("button", { name: "Cancel" }).click();
    await expect(retry).toBeVisible();
    await expect(page.locator(".goat-mux-terminals-bar")).toHaveText("Terminals (1)");
    expect(await terminalsOf(page)).toHaveLength(1);
  }
});

test("an explicit terminal split creates only terminals and dissolves to the selected terminal", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.locator("[data-sidebar-quick-terminal]").click();
  await expectStandalone(page);
  await page.locator("[data-single-terminal] canvas").click();
  await page.keyboard.press("ControlOrMeta+D");
  await expect(page.locator("section[data-mux-pane-kind=terminal] canvas")).toHaveCount(2);
  await expect(page.locator("[data-mux-split]")).toHaveAttribute("data-direction", "horizontal");
  await page.locator("[data-space-row]").hover();
  await page.locator("[data-space-dissolve]").click();
  await expectStandalone(page);
  expect(await terminalsOf(page)).toHaveLength(2);
});

test("dragging a chat onto a standalone terminal preserves the original PTY and quick launch leaves that Space", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.locator("[data-terminal-drawer-toggle]").click();
  await expect(page.locator("[data-terminal-owner=drawer] canvas")).toBeVisible();
  await page.locator("[data-sidebar-quick-terminal]").click();
  await expectStandalone(page);
  const stage = page.locator("[data-mux-stage]");
  const row = page.locator('[data-sidebar-row="goat2-local:t-auth"][data-testid=sidebar-row-card]');
  const box = (await stage.boundingBox())!;
  await row.dragTo(stage, { targetPosition: { x: box.width - 30, y: box.height / 3 }, steps: 16 });
  await expect(stage.locator("section[data-mux-pane-kind=terminal] canvas")).toHaveCount(1);
  await expect(stage.locator("section[data-mux-pane-kind=chat]")).toHaveCount(1);
  await expect(page.locator("[data-space-row]")).toHaveCount(1);
  const before = await spaceRoots(page);
  await page.locator("[data-sidebar-quick-terminal]").click();
  await expectStandalone(page);
  expect(await spaceRoots(page)).toEqual(before);
});

test("a terminal row dropped at the bottom of a standalone terminal makes a vertical terminal Space", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.locator("[data-sidebar-quick-terminal]").click();
  await expectStandalone(page);
  const bar = page.locator(".goat-mux-terminals-bar");
  if (await bar.getAttribute("aria-expanded") === "false") await bar.click();
  const [first] = await terminalsOf(page);
  await page.keyboard.press("ControlOrMeta+Alt+T");
  await expect(bar).toHaveText("Terminals (2)");
  await expectStandalone(page);
  const stage = page.locator("[data-mux-stage]");
  const box = (await stage.boundingBox())!;
  await page.locator('[data-terminal-row="' + first!.terminalId + '"]').dragTo(stage, {
    targetPosition: { x: box.width / 2, y: box.height - 30 }, steps: 16,
  });
  await expect(stage.locator("[data-mux-split]")).toHaveAttribute("data-direction", "vertical");
  await expect(stage.locator("section[data-mux-pane-kind=terminal] canvas")).toHaveCount(2);
  expect(await terminalsOf(page)).toHaveLength(2);
});

// MUX-3: terminal lifecycle and chat x terminal workflows on the demo host. The fake host's terminals print what the
// test hands them (OSC sequences included) and end with a chosen reason and exit code.
type FakeTerminalsWindow = {
  __goat2FakeHost: {
    terminals: {
      snapshot(): Array<{ terminalId: string; threadId: string; cwd: string; live: boolean }>;
      print(terminalId: string, data: string): void;
      end(terminalId: string, reason: string, exitCode?: number): void;
      recover(terminalId: string, outcome: { type: "restart"; data: string }): void;
    };
  };
};

const terminalsOf = (page: Page) => page.evaluate(() => (window as unknown as FakeTerminalsWindow).__goat2FakeHost.terminals.snapshot());
const printTo = (page: Page, terminalId: string, data: string) => page.evaluate(([id, text]) => (window as unknown as FakeTerminalsWindow).__goat2FakeHost.terminals.print(id as string, text as string), [terminalId, data]);
const endTerminal = (page: Page, terminalId: string, reason: string, exitCode?: number) => page.evaluate(([id, why, code]) => (window as unknown as FakeTerminalsWindow).__goat2FakeHost.terminals.end(id as string, why as string, code as number | undefined), [terminalId, reason, exitCode] as const);

test("Cmd+J opens [Chat | Terminal]; OSC title and cwd follow the shell; a split inherits the live folder; Cmd+J hands focus back", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator("[data-mux-stage]")).toBeVisible();
  await expect(page.locator("[data-mux-pane-id]")).toHaveCount(0);

  await page.locator("body").click({ position: { x: 720, y: 10 } });
  await page.keyboard.press("ControlOrMeta+J");
  const panes = page.locator("[data-mux-pane-id]");
  await expect(panes).toHaveCount(2);
  const terminalPane = page.locator("[data-mux-pane-kind=terminal]").first();
  await expect(terminalPane.locator("canvas")).toHaveCount(1);
  await expect(terminalPane.locator("[data-terminal-ux]")).toHaveAttribute("data-terminal-ux", "live");
  const [first] = await terminalsOf(page);
  expect(first).toBeDefined();

  // A second Cmd+J from the terminal goes back to the chat without a new PTY; a third returns to the terminal.
  await expect.poll(() => page.evaluate(() => document.activeElement?.closest("[data-mux-pane-kind]")?.getAttribute("data-mux-pane-kind") ?? null)).toBe("terminal");
  await page.keyboard.press("ControlOrMeta+J");
  await expect.poll(() => page.evaluate(() => document.activeElement?.closest("[data-mux-pane-kind]")?.getAttribute("data-mux-pane-kind") ?? null)).toBe("chat");
  await page.keyboard.press("ControlOrMeta+J");
  await expect.poll(() => page.evaluate(() => document.activeElement?.closest("[data-mux-pane-kind]")?.getAttribute("data-mux-pane-kind") ?? null)).toBe("terminal");
  expect(await terminalsOf(page)).toHaveLength(1);

  // The shell reports its folder (OSC 7) and the program sets a title (OSC 2); a nested ssh report is ignored.
  await printTo(page, first!.terminalId, "\x1b]7;file://demo/home/me/proj\x07\x1b]2;vim notes.md\x07\x1b]7;file://prod-db/var/lib\x07");
  await expect(terminalPane.locator(".goat-mux-pane-title")).toHaveText("vim notes.md");
  await shot(page, "mux3-terminal-titled");

  await terminalPane.locator("canvas").click();
  await page.keyboard.press("ControlOrMeta+D");
  await expect(panes).toHaveCount(3);
  await expect.poll(async () => (await terminalsOf(page)).length).toBe(2);
  const split = (await terminalsOf(page))[1];
  expect(split?.cwd).toBe("/home/me/proj");
});

test("terminal states: reconnecting freezes input with Retry, exited_error attaches its last lines to chat, Needs-you raises a dot once", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await expect(page.locator("[data-mux-stage]")).toBeVisible();
  // These interactions require a chat beside the terminal. Cmd+J explicitly opens that layout.
  await page.keyboard.press("ControlOrMeta+J");
  const pane = page.locator("[data-mux-pane-kind=terminal]").first();
  await expect(pane.locator("canvas")).toHaveCount(1);
  const [terminal] = await terminalsOf(page);
  const id = terminal!.terminalId;

  // Reconnecting: the buffer stays, input is blocked, the bar offers Retry now.
  await endTerminal(page, id, "core_disconnected");
  await expect(pane.locator("[data-terminal-ux]")).toHaveAttribute("data-terminal-ux", "reconnecting");
  await expect(pane.locator("[data-terminal-ux]")).toHaveAttribute("data-terminal-input-blocked", "true");
  await expect(pane.locator("[data-terminal-retry]")).toBeVisible();
  await expect(pane.locator("canvas")).toHaveCount(1);
  await shot(page, "mux3-reconnecting");
  await page.evaluate((tid) => (window as unknown as FakeTerminalsWindow).__goat2FakeHost.terminals.recover(tid, { type: "restart", data: "back\r\n$ " }), id);
  await expect(pane.locator("[data-terminal-ux]")).toHaveAttribute("data-terminal-ux", "live");

  // Needs-you: an OSC 9 notification while the chat pane has focus raises one toast and the dot; OSC 9;4 progress never does.
  await page.locator("section[data-mux-pane-kind=chat] .goat-mux-pane-title").click();
  await printTo(page, id, "\x1b]9;4;1;40\x07");
  await page.waitForTimeout(300);
  await expect(pane.locator("[data-terminal-needs-you]")).toHaveCount(0);
  await printTo(page, id, "\x1b]9;Build finished\x07\x1b]9;Build finished\x07");
  await expect(pane.locator("[data-terminal-needs-you]")).toHaveCount(1);
  await expect(page.getByText("Build finished").first()).toBeVisible();
  await shot(page, "mux3-needs-you");
  // Focusing the terminal clears its dot; the toast goes on its own.
  await pane.locator("canvas").click();
  await expect(pane.locator("[data-terminal-needs-you]")).toHaveCount(0);
  await expect(page.getByText("Build finished")).toHaveCount(0, { timeout: 15_000 });

  // exited_error: never auto-closed, the exit badge, and the last lines go to the chat composer ANSI-free.
  await printTo(page, id, "\x1b[31mnpm ERR! missing script: build\x1b[0m\r\n");
  await endTerminal(page, id, "exited", 2);
  await expect(pane.locator("[data-terminal-ux]")).toHaveAttribute("data-terminal-ux", "exited_error");
  await expect(pane.locator("[data-terminal-exit-badge]")).toHaveText("2");
  await shot(page, "mux3-exited-error");
  await pane.locator("[data-terminal-attach-last]").click();
  const composer = page.locator("section[data-mux-pane-kind=chat] [contenteditable=true], section[data-mux-pane-kind=chat] textarea").first();
  await expect(composer).toContainText("npm ERR! missing script: build");
  await expect(composer).not.toContainText("[31m");
  await expect(page.locator("[data-mux-pane-kind=terminal]")).toHaveCount(1);
});


// MUX-4: a window under 880px overlays the sidebar and, once a Space's panes no longer fit, shows one pane at a time
// behind the 36px Pane Switcher Strip. Widening back to 1200px shows the same split tree and weights bit for bit.
const spaceRoots = (page: Page) => page.evaluate(() => {
  const raw = window.localStorage.getItem("goat:spaces:v1");
  if (raw === null) return null;
  const parsed = JSON.parse(raw) as { spaces?: Array<{ id: string; layoutTree?: { root?: unknown } }> };
  return JSON.stringify((parsed.spaces ?? []).map((space) => ({ id: space.id, root: space.layoutTree?.root ?? null })));
});

test("narrow desktop: 820px overlays the sidebar and shows the Pane Switcher Strip; 1200px restores the split bit for bit", async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 900 });
  await page.goto("/?fake=1NEM-1");
  const stage = page.locator("[data-mux-stage]");
  await expect(stage).toBeVisible();
  const row = page.locator('[data-sidebar-row="goat2-local:t-auth"][data-testid=sidebar-row-card]');
  await expect(row).toBeVisible();
  const rowBox = (await row.boundingBox())!;
  const stageBox = (await stage.boundingBox())!;
  await page.mouse.move(rowBox.x + 60, rowBox.y + rowBox.height / 2);
  await page.mouse.down();
  await page.mouse.move(rowBox.x + 90, rowBox.y + rowBox.height / 2 + 12, { steps: 4 });
  await page.mouse.move(stageBox.x + stageBox.width - 30, stageBox.y + stageBox.height * 0.3, { steps: 12 });
  await expect(stage).toHaveAttribute("data-pending-split", "single:right");
  await page.mouse.up();
  const panes = page.locator("[data-mux-pane-id]");
  await expect(panes).toHaveCount(2);
  await panes.nth(0).locator(".goat-mux-pane-title").click();
  await page.keyboard.press("ControlOrMeta+J");
  await expect(panes).toHaveCount(3);
  await expect(page.locator("[data-mux-pane-strip]")).toHaveCount(0);
  await expect(page.locator("[data-shell-narrow]")).toHaveAttribute("data-shell-narrow", "false");
  await page.waitForTimeout(700);
  const before = await spaceRoots(page);
  expect(before).not.toBeNull();
  await shot(page, "mux-narrow-1200-before");

  await page.setViewportSize({ width: 820, height: 900 });
  await expect(page.locator("[data-shell-narrow]")).toHaveAttribute("data-shell-narrow", "true");
  const strip = page.locator("[data-mux-pane-strip]");
  await expect(strip).toBeVisible();
  expect(Math.round((await strip.boundingBox())!.height)).toBe(36);
  await expect(page.locator("[data-mux-strip-count]")).toHaveText(/^[1-3]\/3$/);
  await expect(panes.locator("visible=true")).toHaveCount(1);
  await expect(panes).toHaveCount(3);
  await shot(page, "mux-narrow-820-strip");
  const firstTab = page.locator("[data-mux-strip-tab]").first();
  await firstTab.click();
  await expect(page.locator("[data-mux-strip-count]")).toHaveText("1/3");
  await page.locator("[data-mux-strip-next]").click();
  await expect(page.locator("[data-mux-strip-count]")).toHaveText("2/3");
  await expect(panes.locator("visible=true")).toHaveCount(1);
  // The sidebar is an overlay here: Cmd/Ctrl+B opens it over the well and Escape closes it, the desktop preference untouched.
  await page.keyboard.press("ControlOrMeta+B");
  await page.waitForTimeout(300);
  await shot(page, "mux-narrow-820-sidebar-overlay");
  await page.keyboard.press("Escape");

  await page.setViewportSize({ width: 1200, height: 900 });
  await expect(strip).toHaveCount(0);
  await expect(page.locator("[data-shell-narrow]")).toHaveAttribute("data-shell-narrow", "false");
  await expect(panes.locator("visible=true")).toHaveCount(3);
  await page.waitForTimeout(700);
  expect(await spaceRoots(page)).toBe(before);
  await shot(page, "mux-narrow-1200-after");
});
