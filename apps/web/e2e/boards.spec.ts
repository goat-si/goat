// Side-by-side check of every Paper board (docs/PAPER.md §3.5): app shot at the board's size next to
// the board's jpg, written to e2e/out/<id>-sbs.png, plus screen-level assertions and click-throughs.
import { expect, test, type Page } from "@playwright/test";
import { readFileSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const boards = join(here, "../../../design/paper/part1");
const out = join(here, "out");
mkdirSync(out, { recursive: true });
const manifest = JSON.parse(readFileSync(join(boards, "manifest.json"), "utf8")) as Array<{ id: string; w: number; h: number }>;
const size = (id: string) => manifest.find((b) => b.id === id)!;

async function open(page: Page, id: string) {
  const { w, h } = size(id);
  await page.setViewportSize({ width: w, height: h });
  // The demo world is dated at DEMO_NOW (host/demoWorld.ts); lifted v1 code reads Date.now() itself (devlog 070 A2:
  // frozen clock for the thread view), so the browser clock is fixed there too.
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.goto(`/?fake=${id}`);
  await page.waitForTimeout(400);
}

// The needs-you dock (structure/70): the composer's top drawer, v1's panels.
const drawer = (page: Page) => page.locator("[data-chat-composer-top-drawer]");
const choice = (page: Page, label: string) => drawer(page).locator("button[aria-pressed]", { has: page.getByText(label, { exact: true }) });
const primary = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
const received = (page: Page, type: string) => page.evaluate((t) => (window as unknown as { __goat2Fake: { received: Array<{ type: string } & Record<string, unknown>> } }).__goat2Fake.received.filter((f) => f.type === t), type);

export async function sideBySide(page: Page, id: string) {
  const shot = await page.screenshot({ fullPage: false });
  writeFileSync(join(out, `${id}.png`), shot);
  const { w, h } = size(id);
  const board = readFileSync(join(boards, `${id}.jpg`)).toString("base64");
  const sbs = await page.context().newPage();
  await sbs.setViewportSize({ width: w * 2 + 8, height: h });
  await sbs.setContent(`<body style="margin:0;background:#f0f;display:flex;gap:8px"><img src="data:image/jpeg;base64,${board}" width="${w}" height="${h}"><img src="data:image/png;base64,${shot.toString("base64")}" width="${w}" height="${h}"></body>`);
  await sbs.screenshot({ path: join(out, `${id}-sbs.png`) });
  await sbs.close();
  await page.bringToFront();
}

test("2R-1 bot home", async ({ page }) => {
  await open(page, "2R-1");
  await expect(page.getByLabel("Message Reviewer")).toBeVisible();
  await expect(page.locator("[data-bot-row=reviewer]")).toContainText("Your call on #7712");
  await expect(page.locator("[data-tile=main]")).toContainText("GOAT");
  await expect(drawer(page)).toContainText("Merge PR #7712 into main?");
  await expect(page.getByText("Asked: Merge PR #7712 into main?")).toBeVisible();
  await expect(page.getByText("Fix empty list fallback")).toBeVisible();
  await sideBySide(page, "2R-1");
});

test("FF-1 sidebar folds and unfolds", async ({ page }) => {
  await open(page, "2R-1");
  const chatLeft = async () => (await page.getByLabel("Message Reviewer").boundingBox())!.x;
  const before = await chatLeft();
  await page.getByLabel("Toggle main sidebar (⌘B)").first().click();
  await expect(page.locator("[data-sidebar]")).toHaveCount(0);
  expect(await chatLeft()).toBeLessThan(before);
  await page.getByLabel("Toggle main sidebar (⌘B)").first().click();
  await expect(page.locator("[data-sidebar]")).toHaveCount(1);
  await open(page, "FF-1");
  await sideBySide(page, "FF-1");
});

test("U8-1 state notes", async ({ page }) => {
  await open(page, "U8-1");
  await expect(page.getByText("Wicked is asleep.")).toBeVisible();
  await sideBySide(page, "U8-1");
});

test("12P-1 send-first holds the message", async ({ page }) => {
  await open(page, "12P-1");
  await expect(page.getByText("Sent · Reviewer starts when the host connects")).toBeVisible();
  await sideBySide(page, "12P-1");
  // Reviewer's open decision is choice-only (resolve_request decided + optionId) and offline it cannot be answered yet.
  await expect(page.getByLabel("Message Reviewer")).toBeDisabled();
  await page.locator("[data-bot-row=standup]").click();
  await page.getByLabel("Message Standup").fill("one more");
  await page.getByLabel("Message Standup").press("Enter");
  await expect(page.getByText("one more")).toBeVisible();
  await expect(page.getByText("Sent · Standup starts when the host connects")).toBeVisible();
});

test("decision answer goes to the host from the dock; the transcript keeps the record", async ({ page }) => {
  await open(page, "2R-1");
  // A choice-only question: the composer input is disabled until the decision is answered.
  await expect(page.getByLabel("Message Reviewer")).toBeDisabled();
  await expect(primary(page, "Submit answer")).toBeDisabled();
  await choice(page, "Fix first").click();
  await primary(page, "Submit answer").click();
  await expect(drawer(page)).toHaveCount(0);
  expect(await received(page, "resolve_request")).toEqual([expect.objectContaining({ outcome: "decided", optionId: "fix" })]);
  await expect(page.getByText("Asked: Merge PR #7712 into main?")).toBeVisible();
  await expect(page.getByText("· Answered: Fix first")).toBeVisible();
  await expect(page.getByLabel("Message Reviewer")).toBeEnabled();
});

test("a dismissed decision sends cancel and frees the composer", async ({ page }) => {
  await open(page, "2R-1");
  await drawer(page).getByLabel("Dismiss question without answering").click();
  await expect(drawer(page)).toHaveCount(0);
  expect(await received(page, "resolve_request")).toEqual([expect.objectContaining({ outcome: "cancel" })]);
  await expect(page.getByText("· Dismissed")).toBeVisible();
});

test("1KL4-1 rail search adds a bot", async ({ page }) => {
  await open(page, "1KL4-1");
  await page.getByLabel("Add a bot to the rail").first().click();
  await page.getByLabel("Search bots").fill("rev");
  await sideBySide(page, "1KL4-1");
  await page.locator("[data-rail-option=reviewer]").click();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("button", { name: "Reviewer", exact: true }).first()).toBeVisible();
});

test("2PU-1 new bot: create_bot adds the bot", async ({ page }) => {
  await open(page, "2PU-1");
  await expect(page.getByRole("dialog", { name: "New bot" })).toBeVisible();
  await sideBySide(page, "2PU-1");
  await page.getByLabel("Name", { exact: true }).fill("Triage");
  await page.locator("[data-shape=tri]").click();
  await page.locator("[data-color=moss]").click();
  await page.getByLabel("Create bot").click();
  await expect(page.getByRole("dialog", { name: "New bot" })).toHaveCount(0);
  await expect(page.getByLabel("Message Triage")).toBeVisible();
});

test("2D0-1 faces", async ({ page }) => {
  await open(page, "2D0-1");
  await expect(page.getByText("Every bot is a GOAT.")).toBeVisible();
  await sideBySide(page, "2D0-1");
});

test("1FKW-0 drag a row onto the tiles pins it; right-click unpins", async ({ page }) => {
  await open(page, "1FKW-0");
  await page.locator("[data-bot-row=standup]").dragTo(page.locator("[data-pinned-grid]"));
  await expect(page.locator("[data-tile=standup]")).toBeVisible();
  await expect(page.locator("[data-bot-row=standup]")).toHaveCount(0);
  await sideBySide(page, "1FKW-0");
  await page.locator("[data-tile=standup]").click({ button: "right" });
  await expect(page.locator("[data-bot-row=standup]")).toBeVisible();
});

test("1NEM-1 thread view", async ({ page }) => {
  await open(page, "1NEM-1");
  // v1's timeline (lane F wp6): run-b2 starts without a new user message, so v1 treats everything after the last
  // user message as the live turn: "Working for" under the user message, run-b1's work as a collapsed group, the
  // answer, then the running command. Board 1NEM-1 drew a "Worked for" fold instead (reported to the owner).
  const rows = page.locator("[data-timeline-row-kind]");
  await expect(rows).toHaveCount(5);
  expect(await rows.evaluateAll((els) => els.map((e) => e.getAttribute("data-timeline-row-kind")))).toEqual(["message", "working", "work-toggle", "message", "work-live"]);
  await expect(page.getByText("Working for 22s")).toBeVisible();
  await expect(page.getByText("Used 1 tool, changed 1 file, and ran 2 commands")).toBeVisible();
  await expect(page.locator('[data-timeline-row-kind="work-live"]')).toContainText("Running bun");
  await sideBySide(page, "1NEM-1");
});

test("1N65-1 thread mode first entry", async ({ page }) => {
  await open(page, "1N65-1");
  await expect(page.getByText("Priority (2)")).toBeVisible();
  await sideBySide(page, "1N65-1");
});

test("1OXX-1 queued message: edit, reorder via arrows, delete", async ({ page }) => {
  await open(page, "1OXX-1");
  await expect(page.getByText("Also add a regression test for the sidebar key change")).toBeVisible();
  await sideBySide(page, "1OXX-1");
  await page.getByLabel("Edit queued message").click();
  await page.getByLabel("Message", { exact: true }).fill("Also add a regression test (edited)");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect(page.getByText("Also add a regression test (edited)")).toBeVisible();
  await page.getByLabel("Delete queued message").click();
  await expect(page.getByText("Also add a regression test (edited)")).toHaveCount(0);
});

// Paper boards draw icons as stand-in shapes (a solid gray/black square or circle); the app must pass real icons.
async function standInBoxes(page: Page) {
  return page.evaluate(() => [...document.querySelectorAll("body *")].filter((el) => {
    if (el.children.length > 0 || (el.textContent ?? "").trim() !== "") return false;
    const r = el.getBoundingClientRect();
    if (r.width < 4 || r.width > 24 || Math.abs(r.width - r.height) > 0.5) return false;
    const style = getComputedStyle(el);
    if (style.visibility === "hidden") return false;
    // Any CSS color (v1 tokens come back as oklch / color(srgb)) painted on a 1px canvas, read back as sRGB bytes.
    const ctx = Object.assign(document.createElement("canvas"), { width: 1, height: 1 }).getContext("2d")!;
    ctx.fillStyle = style.backgroundColor;
    ctx.fillRect(0, 0, 1, 1);
    const [red, green, blue, alpha] = ctx.getImageData(0, 0, 1, 1).data as unknown as [number, number, number, number];
    return alpha > 128 && Math.max(red, green, blue) - Math.min(red, green, blue) <= 8 && Math.max(red, green, blue) < 0xe0;
  }).map((el) => el.outerHTML.slice(0, 200)));
}

test("icons are real icons: no Paper stand-in shapes on bot home or thread mode", async ({ page }) => {
  for (const id of ["2R-1", "1KL4-1", "25D-0", "1N65-1", "1NEM-1", "1OXX-1"]) {
    await open(page, id);
    expect(await standInBoxes(page), id).toEqual([]);
  }
  // Thread rows lead with the thread's provider mark (v1 SidebarThreadRow ProviderInstanceIcon), the sidebar top with
  // the GOAT mark.
  await expect(page.locator("[data-thread-row=t-auth] [data-provider-icon=codex] svg")).toBeVisible();
  const mark = page.locator("svg[data-goat-mark]");
  await expect(mark).toBeVisible();
  expect((await mark.boundingBox())!.width).toBe(16);
  // Working rows lead with the project's v1 monogram (ProjectFavicon fallback), letters from the project name.
  await expect(page.getByRole("button", { name: "Fix empty list fallback" }).locator("svg text")).toHaveText("OX");
});

test("thread mode: open a thread from the rail and back to bots", async ({ page }) => {
  await open(page, "2R-1");
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await page.locator("[data-thread-row=t-billing]").click();
  await expect(page.locator("[data-timeline=t-billing]")).toBeVisible();
  await page.getByRole("button", { name: "GOAT", exact: true }).first().click();
  await expect(page.getByLabel("Message GOAT")).toBeVisible();
});

test("25D-0 worker thread in the right panel: open, go to thread, back", async ({ page }) => {
  await open(page, "25D-0");
  await expect(page.locator("[data-worker-panel=t-review-7712]")).toContainText("81 passed");
  await sideBySide(page, "25D-0");
  await page.getByLabel("Back to Overview").click();
  await expect(page.getByText("Tasks")).toBeVisible();
  await page.locator("[data-task=t-review-7712]").click();
  await page.getByLabel("Go to thread").click();
  await expect(page.locator("[data-timeline=t-review-7712]")).toBeVisible();
});

test("thread view: reorder queued with arrow keys; edit state resets when switching threads; requests show", async ({ page }) => {
  await open(page, "1OXX-1");
  await page.getByLabel("Message", { exact: true }).fill("second queued");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect(page.getByText("second queued")).toBeVisible();
  const rows = page.getByLabel("Reorder queued message (arrow keys)");
  await rows.first().focus();
  await page.keyboard.press("ArrowDown");
  await expect(page.locator("[data-timeline] ~ * , body").getByText(/regression test|second queued/).first()).toHaveText("second queued");
  await page.getByLabel("Edit queued message").first().click();
  await expect(page.getByLabel("Message", { exact: true })).toHaveValue("second queued");
  await page.locator("[data-thread-row=t-auth]").click();
  await expect(page.getByLabel("Message", { exact: true })).toHaveValue("");
  await expect(drawer(page)).toContainText("Command approval");
  await expect(drawer(page)).toContainText("bun run test:e2e");
});

test("thread mode: start a thread, approve a request, workspace follows the window height", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.getByLabel("New thread").click();
  await page.getByLabel("Message", { exact: true }).fill("Count the TODOs in api-server");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect(page.locator("[data-timeline]")).toContainText("Count the TODOs in api-server");
  await expect(page.getByLabel("Message", { exact: true })).toHaveValue("");
  await page.locator("[data-thread-row=t-auth]").click();
  await expect(page.getByLabel("Message", { exact: true })).toHaveAttribute("placeholder", "Send a message to decline and redirect the agent");
  await drawer(page).getByRole("button", { name: "Approve", exact: true }).click();
  await expect(drawer(page)).toHaveCount(0);
  expect(await received(page, "resolve_request")).toEqual([expect.objectContaining({ requestId: "req-e2e", outcome: "accept" })]);
  for (const height of [760, 1100]) {
    await page.setViewportSize({ width: 1440, height });
    const bg = await page.locator("[data-workspace-bg]").boundingBox();
    expect(Math.round(bg!.y + bg!.height)).toBe(height);
  }
});

test("thread view: questions page one at a time in the dock (n/N, Next question, Previous, Submit answers)", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.locator("[data-thread-row=t-csv]").click();
  await expect(drawer(page)).toContainText("1/3");
  await expect(drawer(page)).toContainText("Which columns go into the export?");
  await expect(primary(page, "Next question")).toBeDisabled();
  // Multi-select: no auto-advance, Next moves on.
  await choice(page, "Date").click();
  await choice(page, "Amount").click();
  await primary(page, "Next question").click();
  await expect(drawer(page)).toContainText("2/3");
  // Single-select: choosing advances after v1's 200 ms.
  await choice(page, "Comma").click();
  await expect(drawer(page)).toContainText("3/3");
  await primary(page, "Previous").click();
  await expect(drawer(page)).toContainText("2/3");
  await page.keyboard.press("Escape");
  await primary(page, "Next question").click();
  await expect(drawer(page)).toContainText("3/3");
  await choice(page, "report.csv").click();
  await primary(page, "Submit answers").click();
  await expect(drawer(page)).toHaveCount(0);
  const answers = await page.evaluate(() => (window as unknown as { __goat2FakeAnswers?: unknown }).__goat2FakeAnswers);
  expect(answers).toEqual({ columns: ["Date", "Amount"], format: "Comma", name: "report.csv" });
});

test("question answers survive resolution exactly (choice-only input, typed text overrides the option)", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.locator("[data-thread-row=t-csv]").click();
  const box = page.getByLabel("Message", { exact: true });
  await choice(page, "Customer").click();
  await primary(page, "Next question").click();
  // The delimiter question is choice-only: the composer input is disabled.
  await expect(box).toBeDisabled();
  await expect(box).toHaveAttribute("placeholder", "Choose an option above");
  await choice(page, "Semicolon").click();
  await expect(drawer(page)).toContainText("3/3");
  await choice(page, "report.csv").click();
  // The composer input is the active question's free-text answer; typing clears the chosen option (v1).
  await box.fill("  report q4.csv");
  await expect(choice(page, "report.csv")).toHaveAttribute("aria-pressed", "false");
  await primary(page, "Submit answers").click();
  await expect(drawer(page)).toHaveCount(0);
  await expect(box).toHaveValue("");
  const answers = await page.evaluate(() => (window as unknown as { __goat2FakeAnswers?: unknown }).__goat2FakeAnswers);
  expect(answers).toEqual({ columns: ["Customer"], format: "Semicolon", name: "  report q4.csv" });
});

test("typing while an approval is open declines it and sends the text to the agent", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.locator("[data-thread-row=t-auth]").click();
  const box = page.getByLabel("Message", { exact: true });
  await box.fill("Skip the e2e suite, run the unit tests");
  await box.press("Enter");
  await expect(drawer(page)).toHaveCount(0);
  expect(await received(page, "resolve_request")).toEqual([expect.objectContaining({ requestId: "req-e2e", outcome: "decline" })]);
  await expect.poll(async () => (await received(page, "send_input")).map((f) => f.text)).toEqual(["Skip the e2e suite, run the unit tests"]);
});

test("thread mode guards: one thread per submit, send while running, one answer at a time", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.getByLabel("New thread").click();
  const box = page.getByLabel("Message", { exact: true });
  await box.fill("Only once please");
  await box.press("Enter");
  await box.press("Enter");
  await page.locator("[data-send]").click({ force: true });
  await expect(page.locator("[data-timeline]")).toContainText("Only once please");
  await expect(page.locator("[data-thread-row]").filter({ hasText: "Only once please" })).toHaveCount(1);
  await page.locator("[data-thread-row=t-billing]").click();
  await box.fill("queue this");
  await expect(page.locator("[data-send]")).toBeVisible();
  await expect(page.getByLabel("Stop")).toBeVisible();
  await page.locator("[data-send]").click();
  await expect(page.getByText("queue this")).toBeVisible();
  await page.locator("[data-thread-row=t-auth]").click();
  await drawer(page).getByRole("button", { name: "Approve", exact: true }).dblclick();
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(drawer(page)).toHaveCount(0);
  expect(await received(page, "resolve_request")).toHaveLength(1);
});

test("a slow host still gets one start_thread and one resolve_request per action", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1&latency=600");
  await expect(page.getByText("Priority (2)")).toBeVisible({ timeout: 10000 });
  const count = (type: string) => page.evaluate((t) => ((window as unknown as { __goat2Fake: { received: Array<{ type: string }> } }).__goat2Fake.received.filter((f) => f.type === t).length), type);
  await page.getByLabel("New thread").click();
  const box = page.getByLabel("Message", { exact: true });
  await box.fill("Slow host thread");
  await box.press("Enter");
  await box.press("Enter");
  await page.locator("[data-send]").click({ force: true });
  await expect(page.locator("[data-timeline]")).toContainText("Slow host thread", { timeout: 10000 });
  expect(await count("start_thread")).toBe(1);
  await page.locator("[data-thread-row=t-auth]").click();
  const approve = drawer(page).getByRole("button", { name: "Approve", exact: true });
  await expect(approve).toBeVisible({ timeout: 10000 });
  await approve.click();
  await drawer(page).getByRole("button", { name: "Decline", exact: true }).click({ force: true });
  await approve.click({ force: true });
  await expect(drawer(page)).toHaveCount(0, { timeout: 10000 });
  expect(await count("resolve_request")).toBe(1);
});
