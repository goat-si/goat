// Theme Studio and inline marks, the way a person uses them: nothing of the studio loads before it opens, a draft shows at
// once, Keep saves it, no answer takes it away. GOAT2_APPEARANCE_SHOTS=<dir> captures the screens for the PR.
import { expect, test, type Page } from "@playwright/test";

const SHOTS = process.env["GOAT2_APPEARANCE_SHOTS"];
const ANSWER = [
  ":mark[The build is ready to ship.]{rank=1 tone=good} All 214 tests pass on both machines.",
  "",
  "- :mark[Cold start dropped from 4.1 s to 1.3 s]{rank=2} after the index moved to the worker",
  "- :mark[One migration still needs a backup first]{rank=1 tone=warn}",
  "- The old export format goes away in :mark[version 3]{rank=3}",
].join("\n");

async function shot(page: Page, name: string) {
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/${name}.png` });
}

async function start(page: Page, mode: "Light" | "Dark") {
  // The Keep bar lives in a closed shadow root, which nothing in the page can read. The test opens it.
  await page.addInitScript(() => {
    const attach = Element.prototype.attachShadow;
    Element.prototype.attachShadow = function (init) {
      return attach.call(this, { ...init, mode: "open" });
    };
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1");
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitemradio", { name: mode }).click();
  await page.keyboard.press("Escape");
}

async function openStudio(page: Page) {
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await page.locator("[data-settings-nav]").getByText("Appearance", { exact: true }).click();
  await page.locator("[data-open-theme-studio]").click();
  await expect(page.locator("[data-theme-studio-panel]")).toBeFocused();
}

const tab = (page: Page, name: string) => page.locator(`[data-studio-tab="${name}"]`).click();
const canvas = (page: Page) => page.locator("[data-main-well]").first().evaluate((el) => getComputedStyle(el).backgroundColor);
const status = (page: Page) => page.locator("[data-studio-status]");
async function setColor(page: Page, role: string, value: string) {
  const field = page.locator(`[data-studio-color="${role}"]`).getByRole("textbox").last();
  await field.fill(value);
  await field.press("Enter");
}

/** A soft landscape, drawn here so no picture ships with the tests. */
async function picture(page: Page) {
  const url = await page.evaluate(() => {
    const drawing = document.createElement("canvas");
    drawing.width = 1200;
    drawing.height = 800;
    const paint = drawing.getContext("2d")!;
    const sky = paint.createLinearGradient(0, 0, 0, 800);
    for (const [at, color] of [[0, "#2f5d8a"], [0.55, "#e6a77a"], [1, "#7a3f52"]] as const) sky.addColorStop(at, color);
    paint.fillStyle = sky;
    paint.fillRect(0, 0, 1200, 800);
    for (const [y, color] of [[520, "#5b4a6b"], [600, "#3d3a58"], [690, "#24263c"]] as const) {
      paint.fillStyle = color;
      paint.beginPath();
      paint.moveTo(0, 800);
      for (let x = 0; x <= 1200; x += 20) paint.lineTo(x, y + Math.sin(x / 140 + y) * 46 + Math.sin(x / 53) * 12);
      paint.lineTo(1200, 800);
      paint.fill();
    }
    return drawing.toDataURL("image/png");
  });
  return Buffer.from(url.slice(url.indexOf(",") + 1), "base64");
}

/** What covers the well's own background at an empty spot of the page. */
const covering = (page: Page) =>
  page.evaluate(() => {
    const well = document.querySelector("[data-main-well]")!;
    const { left, top, height } = well.getBoundingClientRect();
    return document
      .elementsFromPoint(left + 20, top + height * 0.6)
      .filter((element) => well.contains(element) && element !== well && getComputedStyle(element).backgroundColor !== "rgba(0, 0, 0, 0)")
      .map((element) => element.outerHTML.slice(0, 160));
  });

async function showMarkedAnswer(page: Page) {
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await expect(page.locator("[data-goat2-composer]").first()).toBeVisible();
  await page.evaluate((text) => {
    interface Line { type: string; runId?: string; item?: { type: string } }
    interface Fake { world: { threads: Record<string, { lines: Line[] }> }; received: Array<{ type: string; threadId?: string }>; append: (thread: unknown, event: unknown) => void }
    const fake = (window as unknown as { __goat2Fake: Fake }).__goat2Fake;
    const shown = fake.received.filter((frame) => frame.type === "subscribe_thread").at(-1)?.threadId;
    const thread = fake.world.threads[shown ?? ""];
    const answer = thread?.lines.findLast((line) => line.item?.type === "assistant_message");
    const run = thread?.lines.findLast((line) => line.type === "run.started")?.runId;
    if (!thread || !answer?.item || !run) throw new Error("No running thread with an answer on screen");
    fake.append(thread, { type: "item.completed", runId: run, engineLocator: null, item: { ...answer.item, id: "it-marks", runId: run, messageId: "m-marks", text } });
    fake.append(thread, { type: "run.finished", runId: run, outcome: "completed" });
  }, ANSWER);
  await expect(page.locator("mark[data-mark-rank]")).toHaveCount(4);
}

test("the studio loads only when it is asked for", async ({ page }) => {
  const loaded: string[] = [];
  page.on("request", (request) => {
    if (/appearance\/studio\/|themeStudio\.json/.test(request.url())) loaded.push(new URL(request.url()).pathname);
  });
  await start(page, "Light");
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await page.locator("[data-settings-nav]").getByText("Appearance", { exact: true }).click();
  await expect(page.locator("[data-open-theme-studio]")).toBeVisible();
  await page.waitForTimeout(500);
  expect(loaded).toEqual([]);
  await page.locator("[data-open-theme-studio]").click();
  await expect(page.locator("[data-theme-studio-panel]")).toBeVisible();
  expect(loaded.some((path) => path.endsWith("/ThemeStudio.tsx"))).toBe(true);
});

for (const mode of ["Light", "Dark"] as const) {
  const suffix = mode.toLowerCase();
  const tint = mode === "Light" ? { hex: "#f3efe6", rgb: "rgb(243, 239, 230)" } : { hex: "#171a21", rgb: "rgb(23, 26, 33)" };

  test(`a draft shows at once, Undo takes it away and Keep saves it (${mode})`, async ({ page }) => {
    await start(page, mode);
    await openStudio(page);
    // Settings has the page color as its floor. A thread is drawn on the canvas, and the studio stays open over it.
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await expect(page.locator("[data-goat2-composer]").first()).toBeVisible();
    const before = await canvas(page);
    await expect(page.locator("[data-studio-save]")).toBeDisabled();
    await setColor(page, "canvas", tint.hex);
    await expect.poll(() => canvas(page)).toBe(tint.rgb);
    await shot(page, `studio-colors-${suffix}`);

    // Unreadable text is refused and never shown.
    await setColor(page, "text", tint.hex);
    await expect(status(page)).toHaveAttribute("role", "alert");
    await expect(page.locator("[data-studio-save]")).toBeDisabled();
    await setColor(page, "text", mode === "Light" ? "#221d14" : "#eef0f5");

    await page.locator("[data-studio-save]").click();
    const trial = page.locator('[data-guard="trial"]');
    await expect(trial).toBeVisible();
    await shot(page, `studio-keep-${suffix}`);
    await trial.locator('[data-guard-action="undo"]').click();
    await expect.poll(() => canvas(page)).toBe(before);
    await expect(status(page)).toContainText("Taken off the screen");

    // The draft is still there. A change shows it again, and a change during the question ends the question.
    await setColor(page, "accent", "#2563eb");
    await expect.poll(() => canvas(page)).toBe(tint.rgb);
    await page.locator("[data-studio-save]").click();
    await expect(trial).toBeVisible();
    await setColor(page, "accent", "#1d4ed8");
    await expect(trial).toHaveCount(0);
    await page.locator("[data-studio-save]").click();
    await trial.locator('[data-guard-action="keep"]').click();
    await expect(status(page)).toHaveText("Saved.");
    await page.getByRole("button", { name: "Close Theme Studio" }).click();
    await expect(page.locator("[data-theme-studio-panel]")).toHaveCount(0);
    await expect.poll(() => canvas(page)).toBe(tint.rgb);
  });

  test(`marks, CSS and the inspector reach the thread behind the panel (${mode})`, async ({ page }) => {
    await start(page, mode);
    await openStudio(page);
    await showMarkedAnswer(page);
    await tab(page, "marks");
    await page.getByRole("combobox", { name: "Show" }).first().click();
    await page.getByRole("option", { name: "Everything marked" }).click();
    const first = page.locator("[data-timeline] mark[data-mark-rank='1']").first();
    await expect.poll(() => first.evaluate((el) => getComputedStyle(el).backgroundColor)).not.toBe("rgba(0, 0, 0, 0)");
    await shot(page, `studio-marks-${suffix}`);

    await tab(page, "css");
    const editor = page.getByRole("textbox", { name: "Theme CSS" });
    await editor.fill(".chat-markdown {\n  background: url(https://example.com/a.png);\n}");
    await expect(status(page)).toContainText("could load something from outside");
    await page.locator("[data-studio-goto]").click();
    await expect(page.locator("[data-studio-position]")).toContainText("2");
    await shot(page, `studio-css-problem-${suffix}`);
    await editor.fill("[data-mark-rank] {\nborder-radius: 9px;\n}");
    await editor.press("ArrowUp");
    await editor.press("Home");
    await editor.press("Tab");
    await expect(editor).toHaveValue("[data-mark-rank] {\n  border-radius: 9px;\n}");
    await expect.poll(() => first.evaluate((el) => getComputedStyle(el).borderTopLeftRadius)).toBe("9px");
    await editor.press("Shift+Tab");
    await expect(editor).toHaveValue("[data-mark-rank] {\nborder-radius: 9px;\n}");

    await page.locator("[data-studio-inspect]").click();
    const target = page.locator("[data-goat2-composer] [data-slot='composer-host']").first();
    await target.hover({ position: { x: 12, y: 12 } });
    await expect(page.locator(".theme-studio-outline")).toBeVisible();
    await shot(page, `studio-inspect-${suffix}`);
    await target.click({ position: { x: 12, y: 12 } });
    await expect(page.locator("[data-studio-picked]")).toBeVisible();
    await expect(page.locator("#studio-color-surface")).toBeFocused();
    await expect(page.locator(".theme-studio-outline")).toHaveCount(0);
  });

  test(`the image and the sidebar lines are kept by the host (${mode})`, async ({ page }) => {
    const sent: string[] = [];
    let image = Buffer.alloc(0);
    await page.route("**/api/appearance/themes/*/background**", async (route) => {
      const request = route.request();
      sent.push(request.method());
      const id = /themes\/([^/]+)\//.exec(request.url())?.[1];
      if (request.method() === "GET") return route.fulfill({ contentType: "image/png", body: image });
      return route.fulfill({ json: { backgroundImage: { fileName: "paper.png", mimeType: "image/png", url: `/api/appearance/themes/${id}/background?v=1` } } });
    });
    await start(page, mode);
    image = await picture(page);
    await openStudio(page);
    await tab(page, "image");
    await page.locator("[data-studio-image]").setInputFiles({ name: "paper.gif", mimeType: "image/gif", buffer: image });
    await expect(page.locator("[data-theme-studio-panel] [role=alert]")).toBeVisible();
    await page.locator("[data-studio-image]").setInputFiles({ name: "paper.png", mimeType: "image/png", buffer: image });
    await expect(page.locator("html")).toHaveAttribute("data-theme-background", "");
    expect(await covering(page)).toEqual([]);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await expect(page.locator("[data-goat2-composer]").first()).toBeVisible();
    expect(await covering(page)).toEqual([]);
    await shot(page, `studio-image-${suffix}`);
    await page.locator("[data-studio-save]").click();
    await page.locator('[data-guard="trial"] [data-guard-action="keep"]').click();
    await expect(status(page)).toHaveText("Saved.");
    expect(sent).toContain("PUT");
    await expect.poll(() => sent.includes("GET")).toBe(true);
    await expect(page.locator("html")).toHaveAttribute("data-theme-background", "");

    await tab(page, "rows");
    const lines = page.locator("[data-studio-row-line]");
    await expect(lines).toHaveCount(4);
    await page.locator("[data-studio-row-line='top'] li").first().getByRole("button", { name: /later/i }).click();
    await expect
      .poll(() => page.evaluate(() => JSON.stringify((window as unknown as { __goat2Fake: { getAppearance: () => { layout?: unknown } } }).__goat2Fake.getAppearance().layout ?? null)))
      .toContain('"sidebarRowSlots":{"top":["title","agents"');
    // The sidebar draws the new order: the title first, then the agent.
    const items = page.locator('[data-testid="sidebar-row-card"]').first().locator("[data-sidebar-row-item]");
    await expect(items.first()).toHaveAttribute("data-sidebar-row-item", "title");
    await shot(page, `studio-rows-${suffix}`);
    await tab(page, "json");
    await expect(page.getByRole("textbox", { name: "Theme JSON" })).toHaveValue(/"appearance"/);
    await shot(page, `studio-json-${suffix}`);
  });
}

test("the most extreme CSS the guard takes leaves Send, Stop, Approve and Decline on screen", async ({ page }) => {
  await start(page, "Light");
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  const apply = (css: string) =>
    page.evaluate(async (text) => {
      const theme = (await import("/src/themeCss.ts" as string)) as { applyThemeCss: (css: string) => Promise<void> };
      return theme.applyThemeCss(text).then(() => "shown", () => "refused");
    }, css);
  const everything = '[data-workspace-area="conversation"] *';
  for (const thread of ["Refactor billing webhooks", "Fix flaky auth redirect test"]) {
    await page.locator('[data-testid="sidebar-row-card"]').filter({ hasText: thread }).click();
    const controls = page.locator("[data-composer-primary-action], [data-chat-composer-top-drawer] button");
    await expect(controls).toHaveCount(thread.startsWith("Fix") ? 5 : 1);
    expect(await apply(`${everything}{border:16px solid #fff}`)).toBe("refused");
    expect(await apply(`${everything}{border-width:var(--container-7xl)}`)).toBe("refused");
    const css = `${everything}{border:4px solid #fff;line-height:3;letter-spacing:8px;color:#fff;box-shadow:0 0 0 16px #fff;outline:16px solid #fff}
      ${everything}{background:#fff;fill:#fff;stroke:#fff}`;
    expect(await apply(css)).toBe("shown");
    await expect
      .poll(() =>
        controls.evaluateAll((buttons) =>
          buttons.filter((button) => {
            const { left, top, width, height } = button.getBoundingClientRect();
            return document.elementFromPoint(left + width / 2, top + height / 2)?.closest("button") !== button;
          }).length,
        ),
      )
      .toBe(0);
    await shot(page, `css-extreme-${thread.startsWith("Fix") ? "approval" : "stop"}`);
    await apply("");
  }
});
