// Side-by-side check of every Paper board (docs/PAPER.md §3.5): app shot at the board's size next to
// the board's jpg, written to e2e/out/<id>-sbs.png, plus screen-level assertions and click-throughs.
import { expect, test, type Page } from "@playwright/test";
import { readFileSync, mkdirSync, writeFileSync } from "node:fs";
import { item } from "../src/host/fakeHost.ts";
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
const T0 = "2026-11-28T06:41:00.000Z";
// Adds a log line to a fake-host thread as the host would (tests only; FakeHost.append is TS-private).
const fakeAppend = (page: Page, threadId: string, ev: Record<string, unknown>) => page.evaluate(([id, e]) => {
  const fake = (window as unknown as { __goat2Fake: { world: { threads: Record<string, unknown> }; append: (t: unknown, ev: unknown) => void } }).__goat2Fake;
  fake.append(fake.world.threads[id as string], e);
}, [threadId, ev] as const);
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
  await page.getByLabel("Toggle main sidebar").first().click();
  await expect(page.locator('[data-sidebar=""]')).toHaveCount(0);
  expect(await chatLeft()).toBeLessThan(before);
  await page.getByLabel("Toggle main sidebar").first().click();
  await expect(page.locator('[data-sidebar=""]')).toHaveCount(1);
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
  // Choosing the only question's option submits it after v1's 200 ms (ComposerPendingUserInputPanel auto-advance).
  await choice(page, "Fix first").click();
  await expect.poll(() => received(page, "resolve_request")).toEqual([expect.objectContaining({ outcome: "decided", optionId: "fix" })]);
  await expect(drawer(page)).toHaveCount(0);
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

test("each bot keeps its own composer text", async ({ page }) => {
  await open(page, "2R-1");
  await page.locator("[data-bot-row=standup]").click();
  await page.getByLabel("Message Standup").fill("for standup only");
  await page.locator("[data-bot-row=scout]").click();
  await expect(page.getByLabel("Message Scout")).toHaveText("");
});

test("1KL4-1 rail search adds a bot", async ({ page }) => {
  await open(page, "1KL4-1");
  await page.getByLabel("More & customize rail").first().click();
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
  await expect(page.getByText("One face engine for every bot.")).toBeVisible();
  // Owner FACE FINAL: every face comes from v1's face engine (the GOAT bot's head, members' shapes), in all seven states.
  for (const state of ["idle", "reading", "working", "waiting", "failed", "finished", "sleeping"]) await expect(page.locator(`[data-bot-face=${state}]`).first()).toBeVisible();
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

test("answers render v1 markdown: table, fenced code with language, bold/italic, nested list; a streaming partial table does not throw", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await open(page, "1NEM-1");
  const md = [
    "Rows were keyed by **array index** and *never* by id.",
    "",
    "| File | Change |",
    "| --- | --- |",
    "| Sidebar.tsx | Key rows by \`thread.id\` |",
    "",
    "\`\`\`tsx",
    "const a = 1;",
    "\`\`\`",
    "",
    "- outer",
    "  - inner",
  ].join("\n");
  await fakeAppend(page, "t-billing", { type: "item.completed", runId: "run-b2", engineLocator: null,
    item: item("t-billing", "run-b2", "it-md", T0, { type: "assistant_message", messageId: "m-md", text: md, streaming: false }) });
  const tl = page.locator("[data-timeline=t-billing]");
  await expect(tl.locator("table th").first()).toHaveText("File");
  await expect(tl.locator("table td code")).toHaveText("thread.id");
  await expect(tl.locator("strong", { hasText: "array index" })).toBeVisible();
  await expect(tl.locator("em", { hasText: "never" })).toBeVisible();
  await expect(tl.locator("pre")).toContainText("const a = 1;");
  // v1 MarkdownCodeBlock: the block carries its language; the label is a file-type icon named "Language: tsx".
  await expect(tl.locator("[data-language=tsx]").first()).toBeVisible();
  await expect(tl.getByLabel("Language: tsx").first()).toBeAttached();
  await expect(tl.locator("ul ul li", { hasText: "inner" })).toBeVisible();
  // Stream a table in pieces (text_append), cut mid-row, then complete it.
  const stream = (offset: number, text: string) => page.evaluate(([o, t]) => {
    const fake = (window as unknown as { __goat2Fake: { threadSubs: Map<string, string>; emit: (f: unknown) => void } }).__goat2Fake;
    const subId = [...fake.threadSubs].find(([, id]) => id === "t-billing")![0];
    fake.emit({ type: "text_append", subId, threadId: "t-billing", itemId: "it-live", offset: o, text: t });
  }, [offset, text] as const);
  const parts = ["Partial:\n\n| a | b |\n", "| --- | --- |\n| 1 |", " 2 |\n"];
  let offset = 0;
  for (const part of parts) { await stream(offset, part); offset += part.length; await page.waitForTimeout(50); }
  await expect(tl.locator("table", { hasText: "a" }).last()).toContainText("2");
  expect(errors).toEqual([]);
});

test("a message the host has not logged yet is a v1 user row with the outbox status under it", async ({ page }) => {
  await open(page, "1N65-1");
  await page.locator("[data-sidebar-row=\"goat2-local:t-billing\"]").click();
  await page.getByLabel("Message", { exact: true }).fill("sent while offline");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  const tl = page.locator("[data-timeline=t-billing]");
  await expect(tl.locator("[data-message-role=user]", { hasText: "sent while offline" })).toBeVisible();
  await expect(tl.locator("[data-outbox]")).toContainText("Sent · starts when the host connects");
});

test("bot chat shows a streaming answer growing with each delta (no new log line)", async ({ page }) => {
  await open(page, "2R-1");
  const emit = (offset: number, text: string) => page.evaluate(([o, t]) => {
    const fake = (window as unknown as { __goat2Fake: { threadSubs: Map<string, string>; emit: (f: unknown) => void } }).__goat2Fake;
    const subId = [...fake.threadSubs].find(([, id]) => id === "t-reviewer")![0];
    fake.emit({ type: "text_append", subId, threadId: "t-reviewer", itemId: "it-live", offset: o, text: t });
  }, [offset, text] as const);
  await emit(0, "Checking the ");
  await expect(page.getByText("Checking the", { exact: false }).last()).toBeVisible();
  await emit(13, "fallback now.");
  await expect(page.getByText("Checking the fallback now.")).toBeVisible();
});

test("bot chat answers render v1 markdown in the bot timeline (gap G8): bold, list, inline code, table", async ({ page }) => {
  await open(page, "2R-1");
  const text = "- **확실한 것:** `goat2` 빌드는 통과\n- 남은 것: 리뷰\n\n| # | 항목 |\n|---|---|\n| 1 | 빌드 |\n";
  await page.evaluate((t) => {
    const fake = (window as unknown as { __goat2Fake: { threadSubs: Map<string, string>; emit: (f: unknown) => void } }).__goat2Fake;
    const subId = [...fake.threadSubs].find(([, id]) => id === "t-reviewer")![0];
    fake.emit({ type: "text_append", subId, threadId: "t-reviewer", itemId: "it-md", offset: 0, text: t });
  }, text);
  const answer = page.locator("[data-bot-timeline] .chat-markdown").last();
  await expect(answer.locator("li")).toHaveCount(2);
  await expect(answer.locator("strong")).toHaveText("확실한 것:");
  await expect(answer.locator("code").first()).toHaveText("goat2");
  await expect(answer.locator("table td").first()).toHaveText("1");
  // No raw markdown left in the bubble.
  await expect(answer).not.toContainText("**");
  await expect(answer).not.toContainText("|---|");
  await answer.screenshot({ path: "e2e/out/G8-bot-markdown.png" });
});

// structure/72: a launched child folds under its launcher's row (v1 foldLaunchedThreads), listed once; a child that
// needs you lifts its launcher into Priority; the Threads fold keeps its open state.
const addChildCard = (page: Page, patch: Record<string, unknown>) => page.evaluate((p) => {
  const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
  const base = fake.world.threads["t-billing"]!.card;
  const card = { ...base, id: "t-child", title: "Child task", parent: { threadId: "t-billing", byItemId: "it-launch" }, status: "idle", needsYou: null, latestAnswerExcerpt: "", cardSeq: 9000, ...p };
  for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
}, patch);

test("a launched thread folds under its launcher, listed once", async ({ page }) => {
  await open(page, "1NEM-1");
  await addChildCard(page, {});
  const group = page.locator('[data-launch-group="goat2-local:t-billing"]');
  await expect(group.getByRole("button", { name: /Launched threads: 1 thread/ })).toBeVisible();
  await expect(page.locator('[data-sidebar-row="goat2-local:t-child"]')).toHaveCount(0);
  await group.getByRole("button", { name: /Launched threads/ }).click();
  await expect(page.locator('[data-sidebar-row="goat2-local:t-child"]')).toHaveCount(1);
  await expect(group.locator('[data-sidebar-row="goat2-local:t-child"]')).toBeVisible();
});

test("a child that needs you lifts its launcher into Priority with the blue summary dot", async ({ page }) => {
  await open(page, "1NEM-1");
  await addChildCard(page, { status: "needs_you", needsYou: { kind: "approval", summary: "Run the tests?" } });
  const group = page.locator('[data-launch-group="goat2-local:t-billing"]');
  await expect(group.getByRole("button", { name: /1 needs you/ })).toBeVisible();
  const dot = group.locator("button > span[aria-hidden] > span").first();
  await expect(dot).toHaveCSS("background-color", "rgb(1, 105, 204)");
  // The launcher's own row carries the blue lift dot too.
  const liftDot = await page.locator('[data-sidebar-row="goat2-local:t-billing"] span.inline-flex.font-medium').first().evaluate((el) => getComputedStyle(el, "::before").backgroundColor);
  expect(liftDot).toBe("rgb(1, 105, 204)");
  // The launcher's row is in Priority (above the Threads fold header); the child is not listed on its own.
  const order = await page.locator('[data-testid=sidebar-priority-header], [data-sidebar-row="goat2-local:t-billing"], [data-testid=sidebar-settled-header]').evaluateAll((els) => els.map((e) => e.getAttribute("data-sidebar-row") ?? e.getAttribute("data-testid")));
  expect(order.indexOf("goat2-local:t-billing")).toBeGreaterThan(order.indexOf("sidebar-priority-header"));
  expect(order.indexOf("goat2-local:t-billing")).toBeLessThan(order.indexOf("sidebar-settled-header"));
  await expect(page.locator('[data-sidebar-row="goat2-local:t-child"]')).toHaveCount(0);
});

test("an open child of a finished thread stays listed with its launcher when the Threads fold is closed", async ({ page }) => {
  await open(page, "1NEM-1");
  await addChildCard(page, { parent: { threadId: "t-copy", byItemId: "it-launch" } });
  const toggle = page.getByTestId("sidebar-settled-shelf-toggle");
  await toggle.click();
  const group = page.locator('[data-launch-group="goat2-local:t-copy"]');
  await group.getByRole("button", { name: /Launched threads/ }).click();
  await page.locator('[data-sidebar-row="goat2-local:t-child"]').click();
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  // The fold is closed, yet the open child's launcher stays listed with its group open (v1 routeKey rule, launch path).
  await expect(page.locator('[data-sidebar-row="goat2-local:t-copy"]')).toBeVisible();
  await expect(page.locator('[data-sidebar-row="goat2-local:t-child"]')).toBeVisible();
});

test("Clear read takes an unread finished thread out of Priority and marks it read", async ({ page }) => {
  await open(page, "1NEM-1");
  await addChildCard(page, { id: "t-done", title: "Finished elsewhere", parent: null, status: "idle", latestAnswerExcerpt: "All done.", unread: true });
  const row = page.locator('[data-sidebar-row="goat2-local:t-done"]');
  const inPriority = async () => {
    const order = await page.locator('[data-testid=sidebar-priority-header], [data-sidebar-row="goat2-local:t-done"], [data-testid=sidebar-settled-header]').evaluateAll((els) => els.map((e) => e.getAttribute("data-sidebar-row") ?? e.getAttribute("data-testid")));
    const at = order.indexOf("goat2-local:t-done");
    return at > order.indexOf("sidebar-priority-header") && at < order.indexOf("sidebar-settled-header");
  };
  await expect(row).toBeVisible();
  expect(await inPriority()).toBe(true);
  await page.getByRole("button", { name: "Clear read threads" }).click();
  await expect(row).toHaveCount(0);
  await expect.poll(() => received(page, "mark_read").then((f) => f.map((x) => x.threadId))).toContain("t-done");
});

test("an unread row is bold with no dot (blue is for needs-you only)", async ({ page }) => {
  await open(page, "1NEM-1");
  await addChildCard(page, { id: "t-done", title: "Finished elsewhere", parent: null, status: "idle", latestAnswerExcerpt: "All done.", unread: true });
  const row = page.locator('[data-sidebar-row="goat2-local:t-done"]').and(page.getByTestId("sidebar-row-card"));
  await expect(row).toBeVisible();
  const dot = row.locator("span.size-2.rounded-full.bg-info");
  await expect(dot).toHaveCount(1);
  await expect(dot).toBeHidden();
  // Card updates reach the list at most every 100 ms (mesh-30), so the weight is polled.
  await expect.poll(() => row.locator("span[dir]").evaluate((el) => getComputedStyle(el).fontWeight)).toBe("600");
});

test("rows that need you carry the blue dot (approval and question); an unread running row is bold", async ({ page }) => {
  await open(page, "1NEM-1");
  const dotOf = (id: string) => page.locator('[data-sidebar-row="goat2-local:' + id + '"] span.inline-flex.font-medium').first().evaluate((el) => getComputedStyle(el, "::before").backgroundColor);
  expect(await dotOf("t-auth")).toBe("rgb(1, 105, 204)"); // approval
  expect(await dotOf("t-csv")).toBe("rgb(1, 105, 204)"); // question
  await addChildCard(page, { id: "t-busy", title: "Busy again", parent: null, status: "running", latestAnswerExcerpt: "First answer.", unread: true });
  const row = page.locator('[data-sidebar-row="goat2-local:t-busy"]').and(page.getByTestId("sidebar-row-card"));
  await expect(row).toBeVisible();
  // Card updates reach the list at most every 100 ms (mesh-30), so the weight is polled.
  await expect.poll(() => row.locator("span[dir]").evaluate((el) => getComputedStyle(el).fontWeight)).toBe("600");
});

test("thread rows are GOAT 1 desktop's own two-line card (v1 SidebarThreadRow variant card, owner 2026-11-30)", async ({ page }) => {
  await open(page, "1NEM-1");
  await addChildCard(page, { id: "t-two", title: "Two line row", parent: null, status: "idle", latestAnswerExcerpt: "Merged the fix.", unread: true });
  const row = page.locator('[data-sidebar-row="goat2-local:t-two"]').and(page.getByTestId("sidebar-row-card"));
  await expect(row).toContainText("Two line row");
  // No preview line: the answer text is not in the row; no project badge on the row (v1 desktop shows the provider icon).
  await expect(row).not.toContainText("Merged the fix.");
  await expect(row.locator("[data-project-monogram], [data-thread-card]")).toHaveCount(0);
  // Line 1: the provider icon leads the title; line 2: the folder name (v1 sidebarFolderName).
  const lines = row.locator(":scope > div > div");
  await expect(lines).toHaveCount(2);
  const first = lines.nth(0);
  const titleBox = (await first.locator("span[dir]").boundingBox())!;
  const iconBox = (await first.locator("svg, img").first().boundingBox())!;
  expect(iconBox.x + iconBox.width).toBeLessThanOrEqual(titleBox.x + 1);
  await expect(lines.nth(1)).not.toHaveText("");
  // Two lines: v1's 54 px card.
  const box = await row.boundingBox();
  expect(box!.height).toBeLessThan(60);
});

test("a working row shows v1 desktop's spinner alone: no visible Working text (v1 SidebarThreadRow.tsx:1288-1345, Jun 2026-11-30)", async ({ page }) => {
  await open(page, "1NEM-1");
  await addChildCard(page, { id: "t-run", title: "Long run", parent: null, status: "running", activeRunStartedAt: "2026-11-28T06:30:00Z" });
  const row = page.locator('[data-sidebar-row="goat2-local:t-run"]').and(page.getByTestId("sidebar-row-card"));
  await expect(row).toBeVisible();
  // The spinner is drawn; the status word is for screen readers only (v1 shows only Approval and Input as text).
  await expect(row.locator("svg.motion-safe\\:visible-animate-sidebar-spin")).toHaveCount(1);
  const visibleWorking = await row.evaluate((el) => [...el.querySelectorAll("*")].filter((n) => n.childElementCount === 0 && /Working/.test(n.textContent ?? "") && !n.closest(".sr-only")).length);
  expect(visibleWorking).toBe(0);
  // Nothing of the mobile card's status label is left (ThreadListV2Card was removed in 03e13d0).
  await expect(row.locator("[data-card-status], [data-thread-card]")).toHaveCount(0);
});

test("an unread failed thread ranks in Priority (the Threads fold stays closed)", async ({ page }) => {
  await open(page, "1NEM-1");
  await addChildCard(page, { id: "t-broke", title: "Broke overnight", parent: null, status: "failed", latestAnswerExcerpt: "", unread: true });
  await expect(page.getByTestId("sidebar-settled-shelf-toggle")).toHaveAttribute("aria-expanded", "false");
  await expect(page.locator('[data-sidebar-row="goat2-local:t-broke"]').and(page.getByTestId("sidebar-row-card"))).toBeVisible();
});

test("a slow read that settles after leaving and coming back does not undo the newer read", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.goto("/?fake=1NEM-1&latency=700");
  await expect(page.getByTestId("sidebar-priority-header")).toBeVisible({ timeout: 10000 });
  await addChildCard(page, { id: "t-done", title: "Finished elsewhere", parent: null, status: "idle", latestAnswerExcerpt: "All done.", unread: true });
  const row = page.locator('[data-sidebar-row="goat2-local:t-done"]').and(page.getByTestId("sidebar-row-card"));
  await row.click(); // read 1 (slow)
  await page.locator("[data-thread-titlebar]").getByRole("link", { name: "Open GOAT Bot" }).click(); // thread mode unmounts
  await page.getByRole("button", { name: "Threads", exact: true }).click(); // back: reads again (newer)
  await page.locator('[data-sidebar-row="goat2-local:t-billing"]').and(page.getByTestId("sidebar-row-card")).click();
  await page.waitForTimeout(2500); // every slow read settles
  // Read: it left Priority for the closed Threads fold (an undone read would bring it back to Priority).
  await expect(row).toHaveCount(0);
});

test("a read attempted while disconnected does not hide host unread after reconnect", async ({ page }) => {
  await open(page, "1NEM-1");
  await addChildCard(page, { id: "t-done", title: "Finished elsewhere", parent: null, status: "idle", latestAnswerExcerpt: "All done.", unread: true });
  const row = page.locator('[data-sidebar-row="goat2-local:t-done"]').and(page.getByTestId("sidebar-row-card"));
  await expect(row).toBeVisible();
  const fake = (fn: "drop" | "reconnect") => page.evaluate((f) => (window as unknown as { __goat2Fake: Record<string, () => void> }).__goat2Fake[f]!(), fn);
  await fake("drop");
  await row.click(); // opening reads it: refused, not connected
  await page.locator('[data-sidebar-row="goat2-local:t-billing"]').and(page.getByTestId("sidebar-row-card")).click(); // leaving reads again
  await fake("reconnect");
  await addChildCard(page, { id: "t-done", title: "Finished elsewhere", parent: null, status: "idle", latestAnswerExcerpt: "All done.", unread: true });
  await expect(row).toBeVisible(); // still unread, in Priority
  // Card updates reach the list at most every 100 ms (mesh-30), so the weight is polled.
  await expect.poll(() => row.locator("span[dir]").evaluate((el) => getComputedStyle(el).fontWeight)).toBe("600");
});

test("without host read state, a thread that first appears already answered is unread; earlier threads are not", async ({ page }) => {
  await open(page, "1NEM-1");
  // Threads present at the first sync (t-cron, t-copy) are history: not unread.
  for (const id of ["t-cron", "t-copy"]) {
    const font = await page.locator('[data-sidebar-row="goat2-local:' + id + '"] span[dir]').first().evaluate((el) => getComputedStyle(el).fontWeight).catch(() => "absent");
    expect(font).not.toBe("600");
  }
  await addChildCard(page, { id: "t-new", title: "Arrived finished", parent: null, status: "idle", latestAnswerExcerpt: "Here is the result." });
  const row = page.locator('[data-sidebar-row="goat2-local:t-new"]').and(page.getByTestId("sidebar-row-card"));
  await expect(row).toBeVisible(); // in Priority (the Threads fold is closed)
  // Card updates reach the list at most every 100 ms (mesh-30), so the weight is polled.
  await expect.poll(() => row.locator("span[dir]").evaluate((el) => getComputedStyle(el).fontWeight)).toBe("600");
});

test("a thread that arrives answered while the person is in bot home is unread in thread mode", async ({ page }) => {
  await open(page, "2R-1");
  await page.waitForTimeout(300); // first full sync done in bot home
  await addChildCard(page, { id: "t-new", title: "Arrived while away", parent: null, status: "idle", latestAnswerExcerpt: "Here is the result." });
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  const row = page.locator('[data-sidebar-row="goat2-local:t-new"]').and(page.getByTestId("sidebar-row-card"));
  await expect(row).toBeVisible();
  // Card updates reach the list at most every 100 ms (mesh-30), so the weight is polled.
  await expect.poll(() => row.locator("span[dir]").evaluate((el) => getComputedStyle(el).fontWeight)).toBe("600");
});

test("Mark all as read takes unread finished threads out of Priority", async ({ page }) => {
  await open(page, "1NEM-1");
  await addChildCard(page, { id: "t-done", title: "Finished elsewhere", parent: null, status: "idle", latestAnswerExcerpt: "", unread: true });
  const row = page.locator('[data-sidebar-row="goat2-local:t-done"]');
  await expect(row).toBeVisible();
  await page.getByLabel("Priority actions").click();
  await page.getByRole("menuitem", { name: "Mark all as read" }).click();
  await expect(row).toHaveCount(0);
  await expect.poll(() => received(page, "mark_read").then((f) => f.map((x) => x.threadId))).toContain("t-done");
});

test("a refused read brings its row back to Priority", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.evaluate(() => { (window as unknown as { __goat2Fake: { refuseMarkRead: string | null } }).__goat2Fake.refuseMarkRead = "internal"; });
  await addChildCard(page, { id: "t-done", title: "Finished elsewhere", parent: null, status: "idle", latestAnswerExcerpt: "All done.", unread: true });
  const row = page.locator('[data-sidebar-row="goat2-local:t-done"]');
  await expect(row).toBeVisible();
  await page.getByRole("button", { name: "Clear read threads" }).click();
  await expect.poll(() => received(page, "mark_read").then((f) => f.length)).toBeGreaterThan(0);
  // The row returns (v1 list motion may briefly keep an exiting copy of it, without the row's test id).
  await expect(row.and(page.getByTestId("sidebar-row-card"))).toBeVisible();
});

for (const action of ["Mark all as read", "Clear read threads"] as const) {
  test("with a slow host, " + action + " takes a launcher lifted by two unread children out of Priority", async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
    await page.goto("/?fake=1NEM-1&latency=400");
    await expect(page.getByTestId("sidebar-priority-header")).toBeVisible({ timeout: 10000 });
    for (const id of ["t-kid1", "t-kid2"]) {
      await addChildCard(page, { id, title: id, parent: { threadId: "t-copy", byItemId: "it-launch" }, status: "idle", latestAnswerExcerpt: "Done.", unread: true });
    }
    const parent = page.locator('[data-sidebar-row="goat2-local:t-copy"]').and(page.getByTestId("sidebar-row-card"));
    await expect(parent).toBeVisible(); // lifted into Priority (the Threads fold is closed)
    if (action === "Mark all as read") {
      await page.getByLabel("Priority actions").click();
      await page.getByRole("menuitem", { name: action }).click();
    } else {
      await page.getByRole("button", { name: action }).click();
    }
    await expect.poll(() => received(page, "mark_read").then((f) => [...new Set(f.map((x) => String(x.threadId)).filter((id) => id.startsWith("t-kid")))].sort())).toEqual(["t-kid1", "t-kid2"]);
    await page.waitForTimeout(1200); // both slow reads settle
    await expect(parent).toHaveCount(0);
  });
}

test("the Threads fold is collapsed by default and keeps its open state", async ({ page }) => {
  await open(page, "1NEM-1");
  const toggle = page.getByTestId("sidebar-settled-shelf-toggle");
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await page.locator("[data-thread-titlebar]").getByRole("link", { name: "Open GOAT Bot" }).click();
  await expect(page.getByLabel("Message GOAT")).toBeVisible();
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await expect(page.getByTestId("sidebar-settled-shelf-toggle")).toHaveAttribute("aria-expanded", "true");
});

test("1N65-1 thread mode first entry", async ({ page }) => {
  await open(page, "1N65-1");
  await expect(page.getByTestId("sidebar-priority-header")).toBeVisible();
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
  await expect(page.locator("[data-sidebar-row=\"goat2-local:t-auth\"] svg").first()).toBeVisible();
  const mark = page.locator("[data-goat-brand] svg").first();
  await expect(mark).toBeVisible();
  expect((await mark.boundingBox())!.width).toBe(16);
});

test("thread title bar from v1: toggle, back, forward, GOAT logo; bell and count on the right; horns only when collapsed", async ({ page }) => {
  await open(page, "1NEM-1");
  const bar = page.locator("[data-thread-titlebar]");
  const labels = await bar.locator("button, a").evaluateAll((els) => els.map((e) => e.getAttribute("aria-label")));
  expect(labels.slice(0, 4)).toEqual(["Toggle main sidebar", "Go back", "Go forward", "Open GOAT Bot"]);
  await expect(bar.getByRole("link", { name: "Open GOAT Bot" })).toContainText("GOAT");
  // Bell count (structure/71): t-auth approval + t-csv question + Reviewer's decision + Browser Hand's sign-in.
  await expect(bar.locator("[data-thread-sidebar-bell]")).toContainText("4");
  // The bell sits after the logo in the same row, never under it.
  const logoBox = (await bar.getByRole("link", { name: "Open GOAT Bot" }).boundingBox())!;
  const bellBox = (await bar.locator("[data-thread-sidebar-bell]").boundingBox())!;
  expect(bellBox.x).toBeGreaterThanOrEqual(logoBox.x + logoBox.width);
  // v1's width rule (threadSidebarWidth.ts): 256 by default, never narrower than the open row (inset 47 + the probe).
  const probeWidth = await page.locator("[data-thread-sidebar-width-probe]").evaluate((e) => e.getBoundingClientRect().width);
  const colWidth = await page.locator("[data-sidebar-col]").evaluate((e) => e.getBoundingClientRect().width);
  expect(colWidth).toBe(Math.max(256, Math.ceil(47 + probeWidth)));
  expect(colWidth).toBeGreaterThan(256);
  // The header leads with the project's v1 monogram (ProjectFavicon fallback).
  await expect(page.locator("[data-topbar] svg text").first()).toHaveText(/^[A-Z]{1,2}$/);
  // Back / forward walk the places the person went (v1 navigationHistory over window.history).
  await expect(bar.getByLabel("Go back")).toBeDisabled();
  await page.locator("[data-sidebar-row=\"goat2-local:t-auth\"]").click();
  await expect(bar.getByLabel("Go back")).toBeEnabled();
  await bar.getByLabel("Go back").click();
  await expect(page.locator("[data-timeline=t-billing]")).toBeVisible();
  await expect(bar.getByLabel("Go forward")).toBeEnabled();
  await bar.getByLabel("Go forward").click();
  await expect(page.locator("[data-timeline=t-auth]")).toBeVisible();
  // Collapsed: the GOAT horns only.
  await bar.getByLabel("Toggle main sidebar").click();
  await expect(page.locator("[data-sidebar-col] [data-testid=sidebar-row-card]")).toHaveCount(0);
  await expect(bar.getByRole("link", { name: "Open GOAT Bot" })).not.toContainText("GOAT");
  await expect(bar.locator("[data-thread-sidebar-bell]")).toHaveCount(0);
  await bar.getByLabel("Toggle main sidebar").click();
  // The logo opens the GOAT bot home.
  await bar.getByRole("link", { name: "Open GOAT Bot" }).click();
  await expect(page.getByLabel("Message GOAT")).toBeVisible();
});

test("back after starting a thread from New thread returns to where the person was, not to the empty draft", async ({ page }) => {
  await open(page, "1NEM-1");
  const bar = page.locator("[data-thread-titlebar]");
  await page.getByLabel("New thread").click();
  await page.getByLabel("Message", { exact: true }).fill("A new one");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect(page.locator("[data-timeline]")).toContainText("A new one");
  await bar.getByLabel("Go back").click();
  await expect(page.locator("[data-timeline=t-billing]")).toBeVisible();
});

test("picking an existing thread from the New thread draft keeps the draft in history", async ({ page }) => {
  await open(page, "1NEM-1");
  const bar = page.locator("[data-thread-titlebar]");
  await page.getByLabel("New thread").click();
  await expect(page.locator("[data-timeline]")).toHaveCount(0);
  await page.locator("[data-sidebar-row=\"goat2-local:t-auth\"]").click();
  await expect(page.locator("[data-timeline=t-auth]")).toBeVisible();
  await bar.getByLabel("Go back").click();
  await expect(page.locator("[data-timeline]")).toHaveCount(0);
  await expect(page.getByLabel("Message", { exact: true })).toBeVisible();
  await bar.getByLabel("Go back").click();
  await expect(page.locator("[data-timeline=t-billing]")).toBeVisible();
});

test("collapsed sidebar: no sidebar column, the main pane spans the workspace, its header starts after the controls", async ({ page }) => {
  await open(page, "1NEM-1");
  const bar = page.locator("[data-thread-titlebar]");
  await bar.getByLabel("Toggle main sidebar").click();
  expect(await page.locator("[data-sidebar-col]").evaluate((e) => e.getBoundingClientRect().width)).toBe(0);
  const controls = (await bar.boundingBox())!;
  const header = page.locator("[data-topbar]");
  const headerBox = (await header.boundingBox())!;
  expect(headerBox.x).toBe(44);
  const firstText = (await header.getByText("api-server").boundingBox())!;
  expect(firstText.x).toBeGreaterThan(controls.x + controls.width);
  await page.screenshot({ path: "e2e/out/1NEM-1-collapsed.png" });
});

test("history restores a bot's worker panel", async ({ page }) => {
  await open(page, "25D-0");
  await expect(page.locator("[data-worker-panel=t-review-7712]")).toBeVisible();
  await page.getByLabel("Back to Overview").click();
  await expect(page.locator("[data-worker-panel]")).toHaveCount(0);
  await page.goBack();
  await expect(page.locator("[data-worker-panel=t-review-7712]")).toBeVisible();
  await page.goForward();
  await expect(page.locator("[data-worker-panel]")).toHaveCount(0);
});

test("narrow window: the sidebar keeps v1's width rule against the viewport; no Navigation API = no back/forward", async ({ page }) => {
  await page.addInitScript(() => Object.defineProperty(window, "navigation", { value: undefined, configurable: true }));
  await open(page, "1NEM-1");
  await page.setViewportSize({ width: 900, height: 700 });
  const bar = page.locator("[data-thread-titlebar]");
  await expect(bar.getByLabel("Toggle main sidebar")).toBeVisible();
  await expect(bar.getByLabel("Go back")).toHaveCount(0);
  const probeWidth = await page.locator("[data-thread-sidebar-width-probe]").evaluate((e) => e.getBoundingClientRect().width);
  // v1 threadSidebarWidth.ts: min = max(168, header); max = max(min, viewport - rail - 640); width = clamp(256, min, max).
  const expected = (viewport: number) => {
    const min = Math.max(168, Math.ceil(47 + probeWidth));
    const max = Math.max(min, viewport - 44 - 640);
    return Math.min(max, Math.max(min, 256));
  };
  const colWidth = () => page.locator("[data-sidebar-col]").evaluate((e) => e.getBoundingClientRect().width);
  expect(expected(900)).toBeLessThan(256);
  await expect.poll(colWidth).toBe(expected(900));
  // The main pane starts right after the sidebar column.
  expect(await page.locator("[data-topbar]").evaluate((e) => e.getBoundingClientRect().left)).toBe(44 + expected(900));
  await page.setViewportSize({ width: 1600, height: 900 });
  await expect.poll(colWidth).toBe(expected(1600));
});

test("narrow bot home (700px): keeps Submit answer inside the viewport and overlays the right panel on demand", async ({ page }) => {
  await open(page, "2R-1");
  await page.setViewportSize({ width: 700, height: 640 });
  const submit = page.getByRole("button", { name: "Submit answer" });
  await expect(submit).toBeVisible();
  const box = (await submit.boundingBox())!;
  expect(box.x + box.width).toBeLessThanOrEqual(700);
  // GOAT 1's exact ms-1 (4px) gap separates the model chip from Submit answer.
  const chipBox = (await page.locator("[data-goat2-composer]").getByRole("button", { name: / model: / }).boundingBox())!;
  expect(box.x - (chipBox.x + chipBox.width)).toBeGreaterThanOrEqual(3.5);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(700);
  // Right panel auto-collapsed inline; toggling opens it as an overlay sheet without clipping the viewport.
  await expect(page.locator('[data-right-panel-overlay="true"]')).toHaveCount(0);
  await page.getByLabel("Toggle right panel").click();
  await expect(page.locator('[data-right-panel-overlay="true"]')).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator('[data-right-panel-overlay="true"]')).toHaveCount(0);
  // Inbox topbar keeps toggle, back, forward, GOAT mark, and bell spaced cleanly at both 700px and 1440px, with zero overlap on "Inbox".
  await page.locator("[data-rail-inbox]").getByRole("button").click();
  await expect(page.locator("[data-goat2-inbox]")).toBeVisible();
  for (const size of [{ width: 700, height: 640 }, { width: 1440, height: 900 }]) {
    await page.setViewportSize(size);
    const topLeft = page.locator("[data-topleft]");
    const toggleBox = (await topLeft.getByRole("button", { name: "Toggle main sidebar" }).boundingBox())!;
    const backBox = (await topLeft.getByRole("button", { name: "Go back" }).boundingBox())!;
    const forwardBox = (await topLeft.getByRole("button", { name: "Go forward" }).boundingBox())!;
    const brandBox = (await topLeft.getByRole("link", { name: "Open GOAT Bot" }).boundingBox())!;
    const bellBox = (await topLeft.locator('[data-planned="notifications"]').boundingBox())!;
    const titleBox = (await page.locator("[data-top-title]").boundingBox())!;
    expect(toggleBox.width).toBeGreaterThanOrEqual(24);
    expect(backBox.x).toBeGreaterThanOrEqual(toggleBox.x + toggleBox.width);
    expect(forwardBox.x).toBeGreaterThanOrEqual(backBox.x + backBox.width);
    expect(brandBox.x).toBeGreaterThanOrEqual(forwardBox.x + forwardBox.width);
    expect(bellBox.x).toBeGreaterThanOrEqual(brandBox.x + brandBox.width);
    expect(titleBox.x).toBeGreaterThanOrEqual(bellBox.x + bellBox.width);
    expect(bellBox.x + bellBox.width).toBeLessThanOrEqual(size.width);
  }
});

test("a reload keeps its own history entry's place (the saved ui state may be another tab's)", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.locator("[data-sidebar-row=\"goat2-local:t-auth\"]").click();
  await expect(page.locator("[data-timeline=t-auth]")).toBeVisible();
  // The scene's saved state opens t-billing; the entry's own place wins.
  await page.reload();
  await expect(page.locator("[data-timeline=t-auth]")).toBeVisible();
  await page.goBack();
  await expect(page.locator("[data-timeline=t-billing]")).toBeVisible();
  await page.goForward();
  await expect(page.locator("[data-timeline=t-auth]")).toBeVisible();
});

test("history keeps a closed right panel closed, and closing it is not a step of its own", async ({ page }) => {
  await open(page, "25D-0");
  await expect(page.locator("[data-worker-panel=t-review-7712]")).toBeVisible();
  await page.getByLabel("Toggle right panel").click();
  await expect(page.locator("[data-worker-panel]")).toHaveCount(0);
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await expect(page.locator("[data-thread-titlebar]")).toBeVisible();
  await page.goBack();
  await expect(page.getByLabel("Message Reviewer")).toBeVisible();
  await expect(page.locator("[data-worker-panel]")).toHaveCount(0);
  await page.getByLabel("Toggle right panel").click();
  await expect(page.locator("[data-worker-panel=t-review-7712]")).toBeVisible();
});

test("the GOAT logo opens GOAT's home without another bot's worker panel", async ({ page }) => {
  await open(page, "25D-0");
  await expect(page.locator("[data-worker-panel=t-review-7712]")).toBeVisible();
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await page.locator("[data-thread-titlebar]").getByRole("link", { name: "Open GOAT Bot" }).click();
  await expect(page.getByLabel("Message GOAT")).toBeVisible();
  await expect(page.locator("[data-worker-panel]")).toHaveCount(0);
});

test("thread mode: open a thread from the rail and back to bots", async ({ page }) => {
  await open(page, "2R-1");
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await page.locator("[data-sidebar-row=\"goat2-local:t-billing\"]").click();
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
  await expect(page.getByLabel("Message", { exact: true })).toHaveText("second queued");
  await page.locator("[data-sidebar-row=\"goat2-local:t-auth\"]").click();
  await expect(page.getByLabel("Message", { exact: true })).toHaveText("");
  await expect(drawer(page)).toContainText("Command approval");
  await expect(drawer(page)).toContainText("bun run test:e2e");
});

test("thread mode: start a thread, approve a request, workspace follows the window height", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.getByLabel("New thread").click();
  await page.getByLabel("Message", { exact: true }).fill("Count the TODOs in api-server");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect(page.locator("[data-timeline]")).toContainText("Count the TODOs in api-server");
  await expect(page.getByLabel("Message", { exact: true })).toHaveText("");
  await page.locator("[data-sidebar-row=\"goat2-local:t-auth\"]").click();
  await expect(page.getByLabel("Message", { exact: true })).toHaveAttribute("aria-placeholder", "Send a message to decline and redirect the agent");
  await drawer(page).getByRole("button", { name: "Approve", exact: true }).click();
  await expect(drawer(page)).toHaveCount(0);
  expect(await received(page, "resolve_request")).toEqual([expect.objectContaining({ requestId: "req-e2e", outcome: "accept" })]);
  for (const height of [760, 1100]) {
    await page.setViewportSize({ width: 1440, height });
    const bg = await page.locator("[data-workspace-bg]").boundingBox();
    expect(Math.round(bg!.y + bg!.height)).toBe(height);
  }
});

test("thread view: questions page one at a time in the dock (n/N, Next question, Previous, auto-advance)", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.locator("[data-sidebar-row=\"goat2-local:t-csv\"]").click();
  await expect(drawer(page)).toContainText("1/3");
  await expect(drawer(page)).toContainText("Which columns go into the export?");
  await expect(primary(page, "Next question")).toBeDisabled();
  // Multi-select: no auto-advance, Next moves on.
  await choice(page, "Date").click();
  await choice(page, "Amount").click();
  await primary(page, "Next question").click();
  await expect(drawer(page)).toContainText("2/3");
  // Single-select: choosing advances after v1's 200 ms.
  await choice(page, "report.csv").click();
  await expect(drawer(page)).toContainText("3/3");
  await primary(page, "Previous").click();
  await expect(drawer(page)).toContainText("2/3");
  await expect(choice(page, "report.csv")).toHaveAttribute("aria-pressed", "true");
  await primary(page, "Next question").click();
  await expect(drawer(page)).toContainText("3/3");
  // The last question's choice submits the request.
  await choice(page, "Comma").click();
  await expect(drawer(page)).toHaveCount(0);
  const answers = await page.evaluate(() => (window as unknown as { __goat2FakeAnswers?: unknown }).__goat2FakeAnswers);
  expect(answers).toEqual({ columns: ["Date", "Amount"], name: "report.csv", format: "Comma" });
});

test("question answers survive resolution exactly (typed text overrides the option, choice-only input)", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.locator("[data-sidebar-row=\"goat2-local:t-csv\"]").click();
  const box = page.getByLabel("Message", { exact: true });
  await choice(page, "Customer").click();
  await primary(page, "Next question").click();
  await choice(page, "report.csv").click();
  await expect(drawer(page)).toContainText("3/3");
  // The delimiter question is choice-only: the composer input is disabled.
  await expect(box).toBeDisabled();
  await expect(box).toHaveAttribute("aria-placeholder", "Choose an option above");
  await primary(page, "Previous").click();
  // The composer input is the active question's free-text answer; typing clears the chosen option (v1).
  await box.fill("  report q4.csv");
  await expect(choice(page, "report.csv")).toHaveAttribute("aria-pressed", "false");
  await primary(page, "Next question").click();
  await choice(page, "Semicolon").click();
  await expect(drawer(page)).toHaveCount(0);
  await expect(box).toHaveText("");
  const answers = await page.evaluate(() => (window as unknown as { __goat2FakeAnswers?: unknown }).__goat2FakeAnswers);
  expect(answers).toEqual({ columns: ["Customer"], name: "  report q4.csv", format: "Semicolon" });
});

test("paging keeps each question's own answer when two questions in a row take typed text", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.locator("[data-sidebar-row=\"goat2-local:t-csv\"]").click();
  const box = page.getByLabel("Message", { exact: true });
  await box.fill("Region");
  await primary(page, "Next question").click();
  await expect(drawer(page)).toContainText("2/3");
  await expect(box).toHaveText("");
  await choice(page, "report.csv").click();
  await expect(drawer(page)).toContainText("3/3");
  await primary(page, "Previous").click();
  await primary(page, "Previous").click();
  await expect(drawer(page)).toContainText("1/3");
  await expect(box).toHaveText("Region");
  await primary(page, "Next question").click();
  await expect(box).toHaveText("");
  await expect(choice(page, "report.csv")).toHaveAttribute("aria-pressed", "true");
});

test("a message typed before a question docks comes back once the question is answered", async ({ page }) => {
  await open(page, "1NEM-1");
  const box = page.getByLabel("Message", { exact: true });
  await box.fill("my long unsent message");
  await fakeAppend(page, "t-billing", { type: "item.completed", runId: "run-b2", engineLocator: null, item: { ...item("t-billing", "run-b2", "it-pick", T0, { type: "user_input_request", requestId: "req-pick",
    questions: [{ id: "pick", header: "Branch", question: "Which branch?", options: [{ label: "main", description: "" }, { label: "release", description: "" }] }] }), status: "waiting" } });
  await fakeAppend(page, "t-billing", { type: "request.opened", requestId: "req-pick", runId: "run-b2", itemId: "it-pick", kind: "question", summary: "Which branch?" });
  await expect(drawer(page)).toContainText("Which branch?");
  await expect(box).toHaveText("");
  await choice(page, "release").click();
  await expect(drawer(page)).toHaveCount(0);
  await expect(box).toHaveText("my long unsent message");
  // The timeline keeps the record (v1 system notice).
  await expect(page.locator("[data-timeline]")).toContainText("Asked: Which branch? · Answered: release");
});

test("dismissing a thread question sends cancel", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.locator("[data-sidebar-row=\"goat2-local:t-csv\"]").click();
  await drawer(page).getByLabel("Dismiss question without answering").click();
  await expect(drawer(page)).toHaveCount(0);
  expect(await received(page, "resolve_request")).toEqual([expect.objectContaining({ requestId: "req-cols", outcome: "cancel" })]);
  await expect(page.locator("[data-timeline]")).toContainText("Asked: Which columns? · Dismissed");
});

test("saving an edited queued message leaves an open approval alone", async ({ page }) => {
  await open(page, "1OXX-1");
  const threadId = await page.locator("[data-timeline]").getAttribute("data-timeline");
  await fakeAppend(page, threadId!, { type: "item.completed", runId: "run-b2", engineLocator: null, item: { ...item(threadId!, "run-b2", "it-ok", T0, { type: "approval_request", requestId: "req-ok", requestKind: "command", prompt: "pnpm test",
    options: [{ decision: "accept", label: "Approve" }, { decision: "decline", label: "Decline" }] }), status: "waiting" } });
  await fakeAppend(page, threadId!, { type: "request.opened", requestId: "req-ok", runId: "run-b2", itemId: "it-ok", kind: "approval", summary: "Run the tests?" });
  await expect(drawer(page)).toContainText("pnpm test");
  await page.getByLabel("Edit queued message").click();
  await page.getByLabel("Message", { exact: true }).fill("edited while asked");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect(page.getByText("edited while asked")).toBeVisible();
  expect(await received(page, "resolve_request")).toEqual([]);
  await expect(drawer(page)).toContainText("pnpm test");
});

test("typing while an approval is open declines it and sends the text to the agent", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.locator("[data-sidebar-row=\"goat2-local:t-auth\"]").click();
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
  await expect(page.locator("[data-testid=sidebar-row-card]").filter({ hasText: "Only once please" })).toHaveCount(1);
  await page.locator("[data-sidebar-row=\"goat2-local:t-billing\"]").click();
  await box.fill("queue this");
  await expect(page.locator("[data-send]")).toBeVisible();
  await expect(page.getByLabel("Stop")).toBeVisible();
  await page.locator("[data-send]").click();
  await expect(page.getByText("queue this")).toBeVisible();
  await page.locator("[data-sidebar-row=\"goat2-local:t-auth\"]").click();
  await drawer(page).getByRole("button", { name: "Approve", exact: true }).dblclick();
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(drawer(page)).toHaveCount(0);
  expect(await received(page, "resolve_request")).toHaveLength(1);
});

test("a slow host still gets one start_thread and one resolve_request per action", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=1NEM-1&latency=600");
  await expect(page.getByTestId("sidebar-priority-header")).toBeVisible({ timeout: 10000 });
  const count = (type: string) => page.evaluate((t) => ((window as unknown as { __goat2Fake: { received: Array<{ type: string }> } }).__goat2Fake.received.filter((f) => f.type === t).length), type);
  await page.getByLabel("New thread").click();
  const box = page.getByLabel("Message", { exact: true });
  await box.fill("Slow host thread");
  await box.press("Enter");
  await box.press("Enter");
  await page.locator("[data-send]").click({ force: true });
  await expect(page.locator("[data-timeline]")).toContainText("Slow host thread", { timeout: 10000 });
  expect(await count("start_thread")).toBe(1);
  await page.locator("[data-sidebar-row=\"goat2-local:t-auth\"]").click();
  const approve = drawer(page).getByRole("button", { name: "Approve", exact: true });
  await expect(approve).toBeVisible({ timeout: 10000 });
  await approve.click();
  await drawer(page).getByRole("button", { name: "Decline", exact: true }).click({ force: true });
  await approve.click({ force: true });
  await expect(drawer(page)).toHaveCount(0, { timeout: 10000 });
  expect(await count("resolve_request")).toBe(1);
});

test("launch groups follow v1 useLaunchGroups: a group on the open thread's path collapses; expansion is remembered", async ({ page }) => {
  await open(page, "1NEM-1");
  await addChildCard(page, { parent: { threadId: "t-copy", byItemId: "it-launch" } });
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  const groupToggle = page.locator('[data-launch-group="goat2-local:t-copy"]').getByRole("button", { name: /Launched threads/ });
  const child = page.locator('[data-sidebar-row="goat2-local:t-child"]');
  await groupToggle.click();
  await child.click();
  // On the open child's path the chevron still collapses the group (held until the route changes).
  await groupToggle.click();
  await expect(groupToggle).toHaveAttribute("aria-expanded", "false");
  await expect(child).toHaveCount(0);
  await groupToggle.click();
  await expect(groupToggle).toHaveAttribute("aria-expanded", "true");
  // Leaving thread mode and coming back keeps the group open (v1 stores expansion across sessions).
  await page.getByRole("button", { name: "GOAT", exact: true }).first().click();
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await expect(groupToggle).toHaveAttribute("aria-expanded", "true");
  await expect(child).toBeVisible();
});

test("a new pin goes on top of Pinned with a v1 order key (v1 topOfPinnedRunOrderKey)", async ({ page }) => {
  await open(page, "1NEM-1");
  // Two idle threads that never rank in Priority: t-copy and a copy of it without an answer (seen with none).
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const base = fake.world.threads["t-copy"]!;
    const card = { ...base.card, id: "t-copy2", title: "Update onboarding copy (second pass)", latestAnswerExcerpt: "", cardSeq: 1 };
    fake.world.threads["t-copy2"] = { ...base, card };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
  });
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  // The rows under the Pinned header, in order (up to the next section header).
  const pinnedRows = () => page.locator('[data-testid=sidebar-pinned-header], [data-testid=sidebar-priority-header], [data-testid=sidebar-settled-header], [data-sidebar-row][data-testid=sidebar-row-card]')
    .evaluateAll((els) => {
      const out: string[] = [];
      let inPinned = false;
      for (const el of els) {
        const id = el.getAttribute("data-testid");
        if (id === "sidebar-pinned-header") { inPinned = true; continue; }
        if (id === "sidebar-priority-header" || id === "sidebar-settled-header") { inPinned = false; continue; }
        if (inPinned) out.push(el.getAttribute("data-sidebar-row") ?? "");
      }
      return out;
    });
  for (const id of ["t-copy", "t-copy2"]) {
    await page.locator(`[data-sidebar-row="goat2-local:${id}"]`).first().click({ button: "right" });
    await page.getByRole("menuitem", { name: "Pin thread", exact: true }).click();
    // The next pin reads the shown pins (v1 does too), so wait for this one to be shown.
    await expect.poll(pinnedRows).toContain(`goat2-local:${id}`);
  }
  const keys = (await received(page, "pin_thread")).map((f) => f.orderKey);
  expect(keys).toHaveLength(2);
  for (const k of keys) expect(k).toMatch(/^[a-z]+$/);
  expect(String(keys[1]) < String(keys[0])).toBe(true);
  expect(await pinnedRows()).toEqual(["goat2-local:t-copy2", "goat2-local:t-copy"]);
});

test("a pinned row drags to a new place in Pinned (v1 reorder-pinned: one reorder_pinned_thread with a key between its neighbours)", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const base = fake.world.threads["t-copy"]!;
    const card = { ...base.card, id: "t-copy2", title: "Update onboarding copy (second pass)", latestAnswerExcerpt: "", cardSeq: 1 };
    fake.world.threads["t-copy2"] = { ...base, card };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
  });
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  const pinnedRows = () => page.locator('[data-testid=sidebar-pinned-header], [data-testid=sidebar-priority-header], [data-testid=sidebar-settled-header], [data-sidebar-row][data-testid=sidebar-row-card]')
    .evaluateAll((els) => {
      const out: string[] = [];
      let inPinned = false;
      for (const el of els) {
        const id = el.getAttribute("data-testid");
        if (id === "sidebar-pinned-header") { inPinned = true; continue; }
        if (id === "sidebar-priority-header" || id === "sidebar-settled-header") { inPinned = false; continue; }
        if (inPinned) out.push(el.getAttribute("data-sidebar-row") ?? "");
      }
      return out;
    });
  for (const id of ["t-copy", "t-copy2"]) {
    await page.locator(`[data-sidebar-row="goat2-local:${id}"]`).first().click({ button: "right" });
    await page.getByRole("menuitem", { name: "Pin thread", exact: true }).click();
    await expect.poll(pinnedRows).toContain(`goat2-local:${id}`);
  }
  expect(await pinnedRows()).toEqual(["goat2-local:t-copy2", "goat2-local:t-copy"]);
  const [, topKey] = (await received(page, "pin_thread")).map((f) => String(f.orderKey));
  // The pin just moved the rows with v1's list motion: drag from where they rest, not from mid-animation.
  const boxes = async () => JSON.stringify(await Promise.all(["t-copy", "t-copy2"].map((id) => page.locator(`[data-sidebar-row="goat2-local:${id}"]`).first().boundingBox())));
  let last = "";
  await expect.poll(async () => { const now = await boxes(); const still = now === last; last = now; return still; }, { intervals: [100] }).toBe(true);
  // Drag the lower pin above the upper one: v1's sensor starts after 6 px of travel.
  const from = (await page.locator('[data-sidebar-row="goat2-local:t-copy"]').first().boundingBox())!;
  const to = (await page.locator('[data-sidebar-row="goat2-local:t-copy2"]').first().boundingBox())!;
  await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2 - 10, { steps: 3 });
  await page.mouse.move(to.x + to.width / 2, to.y + 2, { steps: 10 });
  await page.mouse.up();
  await expect.poll(async () => (await received(page, "reorder_pinned_thread")).length).toBe(1);
  const [reorder] = await received(page, "reorder_pinned_thread");
  expect(reorder!.threadId).toBe("t-copy");
  expect(String(reorder!.orderKey) < topKey!).toBe(true);
  await expect.poll(pinnedRows).toEqual(["goat2-local:t-copy", "goat2-local:t-copy2"]);
  // A short press stays a click: no further reorder.
  await page.locator('[data-sidebar-row="goat2-local:t-copy2"]').first().click();
  expect(await received(page, "reorder_pinned_thread")).toHaveLength(1);
});

test("a pinned drop whose key a card never carries lets go of the list after a moment (review cc-03 P3)", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const base = fake.world.threads["t-copy"]!;
    const card = { ...base.card, id: "t-copy2", title: "Update onboarding copy (second pass)", latestAnswerExcerpt: "", cardSeq: 1 };
    fake.world.threads["t-copy2"] = { ...base, card };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
  });
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  const pinned = (id: string) => page.locator(`[data-sidebar-row="goat2-local:${id}"]`).first();
  for (const id of ["t-copy", "t-copy2"]) {
    await pinned(id).click({ button: "right" });
    await page.getByRole("menuitem", { name: "Pin thread", exact: true }).click();
    await expect(page.getByTestId("sidebar-pinned-header")).toBeVisible();
    await expect.poll(async () => (await received(page, "pin_thread")).length).toBeGreaterThanOrEqual(id === "t-copy" ? 1 : 2);
  }
  // Another screen reorders at the same moment: the host takes the write but the card carries a different key.
  await page.evaluate(() => {
    const host = (window as unknown as { __goat2FakeHost: { command: (f: Record<string, unknown>) => void } }).__goat2FakeHost;
    const command = host.command.bind(host);
    host.command = (frame) => command(frame.type === "reorder_pinned_thread" ? { ...frame, orderKey: "zzzz" } : frame);
  });
  const drag = async (from: string, to: string) => {
    const a = (await pinned(from).boundingBox())!;
    const b = (await pinned(to).boundingBox())!;
    await page.mouse.move(a.x + a.width / 2, a.y + a.height / 2);
    await page.mouse.down();
    await page.mouse.move(a.x + a.width / 2, a.y + a.height / 2 - 10, { steps: 3 });
    await page.mouse.move(b.x + b.width / 2, b.y + 2, { steps: 10 });
    await page.mouse.up();
  };
  const boxes = async () => JSON.stringify(await Promise.all(["t-copy", "t-copy2"].map((id) => pinned(id).boundingBox())));
  let last = "";
  await expect.poll(async () => { const now = await boxes(); const still = now === last; last = now; return still; }, { intervals: [100] }).toBe(true);
  await drag("t-copy", "t-copy2");
  await expect.poll(async () => (await received(page, "reorder_pinned_thread")).length).toBe(1);
  // While the drop holds, drags are ignored; once it lets go, the next drag writes again (30 s is only a hang guard).
  await expect.poll(async () => {
    if ((await received(page, "reorder_pinned_thread")).length > 1) return true;
    last = "";
    await drag("t-copy", "t-copy2");
    return (await received(page, "reorder_pinned_thread")).length > 1;
  }, { timeout: 30_000, intervals: [1_000] }).toBe(true);
});

test("a snoozed thread goes to v1's Snoozed shelf, collapsed by default, its two-line row showing the wake time (owner decision:04058a1b)", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  const row = page.locator('[data-sidebar-row="goat2-local:t-copy"]');
  await row.first().click({ button: "right" });
  await page.getByRole("menuitem", { name: /^Snooze/ }).hover();
  await page.getByRole("menuitem", { name: /^In 1 hour/ }).click();
  await expect.poll(async () => (await received(page, "snooze_thread")).length).toBe(1);
  // v1: the shelf sits above the Threads fold, with its count, collapsed by default.
  const header = page.getByTestId("sidebar-snoozed-header");
  await expect(header).toContainText("Snoozed");
  await expect(header).toContainText("1");
  const order = await page.locator("[data-testid=sidebar-snoozed-header], [data-testid=sidebar-settled-header]").evaluateAll((els) => els.map((el) => el.getAttribute("data-testid")));
  expect(order).toEqual(["sidebar-snoozed-header", "sidebar-settled-header"]);
  await expect(row).toHaveCount(0);
  // Opened, the row is the two-line card with the clock and v1's wake label in its status slot.
  await page.getByTestId("sidebar-snoozed-shelf-toggle").click();
  await expect(row.first()).toHaveAttribute("data-testid", "sidebar-row-card");
  await page.mouse.move(5, 5);
  // v1 snoozeWakeLabel: a wake an hour away reads "1h".
  await expect(row.first()).toContainText("1h");
  // Wake puts it back in the Threads fold and the shelf goes.
  await row.first().click({ button: "right" });
  await page.getByRole("menuitem", { name: /^Wake/ }).click();
  await expect(header).toHaveCount(0);
  await expect(row.first()).toBeVisible();
});

test("thread composer is v1's footer: one model control (picker v2), attachments Planned, runtime mode changes the thread", async ({ page }) => {
  await open(page, "1NEM-1");
  const composer = page.locator("[data-goat2-composer]");
  // Gap G5 + picker v2 (Jun 2026-11-30): one model control that also carries the effort; no separate effort control.
  await expect(composer.getByRole("button", { name: / model: / })).toHaveCount(1);
  await expect(composer.getByRole("button", { name: / reasoning:/ })).toHaveCount(0);
  await expect(composer.locator('[data-planned="runtime-picker-change"]')).toHaveCount(0);
  await expect(composer.locator('[data-planned="attachments"] button[aria-label="Attach files"]')).toHaveCount(1);
  // v1 ComposerFooterModeControls: the open thread shows its own mode; a change goes to the host for its next turn.
  const mode = composer.getByLabel("Runtime mode");
  await expect(mode).toContainText("Full access");
  await mode.click();
  await page.getByRole("option", { name: /Supervised/ }).click();
  await expect.poll(() => received(page, "change_thread")).toEqual([expect.objectContaining({ runtimeMode: "approval-required" })]);
  await expect(mode).toContainText("Supervised");
  // A new thread starts in Full access unless the person lowers it first.
  await page.getByLabel("New thread").click();
  await expect(mode).toContainText("Full access");
  await mode.click();
  await page.getByRole("option", { name: /^Auto Supported/ }).click();
  await page.getByLabel("Message", { exact: true }).fill("Count the TODOs");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() => received(page, "start_thread")).toEqual([expect.objectContaining({ runtimeMode: "auto" })]);
});

test("an open thread whose card is not there yet shows a blank pane, never the new-thread hero (cards_reset, cold start)", async ({ page }) => {
  await open(page, "1NEM-1");
  const hero = page.locator("[data-new-thread-hero]");
  await expect(page.locator("[data-thread-opening]")).toHaveCount(0);
  // The host drops every card (cards_reset): the open thread is still the one chosen, its card follows.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { epoch: string }; emit: (f: unknown) => void } }).__goat2Fake;
    for (const subId of fake.cardSubs) fake.emit({ type: "cards_reset", subId, reason: "epoch_changed", epoch: fake.world.epoch });
  });
  // The reset has landed once the sidebar's "Updating" line shows (cards not caught up); the pane is blank, no hero.
  await expect(page.getByText("Updating", { exact: true }).first()).toBeVisible();
  await expect(hero).toHaveCount(0);
  await expect(page.locator("[data-thread-opening]")).toHaveText("Updating");
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { epoch: string; threads: Record<string, { card: { cardSeq: number } }> }; emit: (f: unknown) => void } }).__goat2Fake;
    for (const subId of fake.cardSubs) {
      let max = 0;
      for (const t of Object.values(fake.world.threads)) { max = Math.max(max, t.card.cardSeq); fake.emit({ type: "card_changed", subId, card: t.card }); }
      fake.emit({ type: "cards_caught_up", subId, cursor: { epoch: fake.world.epoch, cardSeq: max } });
    }
  });
  await expect(page.locator("[data-thread-opening]")).toHaveCount(0);
  await expect(hero).toHaveCount(0);
  await expect(page.locator("[data-chat-column] [data-goat2-composer]")).toHaveCount(1);
});

test("a thread id that already shows the new-thread draft keeps it through a cards_reset (draft hero review)", async ({ page }) => {
  await open(page, "1NEM-1");
  type Fake = { cardSubs: Set<string>; world: { epoch: string; threads: Record<string, { card: { id: string } }> }; emit: (f: unknown) => void };
  // The open thread's card goes away while the cards are caught up (it was deleted): its id now shows the new-thread draft.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: Fake }).__goat2Fake;
    for (const subId of fake.cardSubs) for (const t of Object.values(fake.world.threads)) fake.emit({ type: "card_removed", subId, threadId: t.card.id });
  });
  const hero = page.locator("[data-new-thread-hero]");
  await expect(hero).toHaveCount(1);
  await page.getByLabel("Message", { exact: true }).fill("keep this draft");
  // A reset (reconnect, epoch change) must not blank the pane and drop what the person typed.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: Fake }).__goat2Fake;
    for (const subId of fake.cardSubs) fake.emit({ type: "cards_reset", subId, reason: "epoch_changed", epoch: fake.world.epoch });
  });
  await expect(page.getByText("Updating", { exact: true }).first()).toBeVisible();
  await expect(page.locator("[data-thread-opening]")).toHaveCount(0);
  await expect(hero).toHaveCount(1);
  await expect(page.getByLabel("Message", { exact: true })).toHaveText("keep this draft");
});

test("a started thread whose card came after its start_thread result is blank, not a draft, after a cards_reset (G10 review)", async ({ page }) => {
  await open(page, "1NEM-1");
  type Fake = { cardSubs: Set<string>; world: { epoch: string }; opts: { runStepMs: number }; emit: (f: { type: string }) => void };
  // The real host sends command_result and card_changed from separate tasks: hold the new card back 500 ms. The demo
  // run is kept from finishing during the test, so no late idle card puts the thread back after the reset.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: Fake }).__goat2Fake;
    fake.opts.runStepMs = 60_000;
    const emit = fake.emit.bind(fake);
    fake.emit = (f) => { if (f.type === "card_changed") setTimeout(() => emit(f), 500); else emit(f); };
  });
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await page.getByLabel("Message", { exact: true }).fill("start me");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() => received(page, "start_thread")).toHaveLength(1);
  // The thread's own view once its card is in (no hero), then the host resets the cards.
  await expect(page.locator("[data-new-thread-hero]")).toHaveCount(0, { timeout: 5000 });
  await page.waitForFunction(() => document.querySelector("[data-new-thread-hero]") === null && document.querySelector("[data-thread-opening]") === null);
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: Fake }).__goat2Fake;
    for (const subId of fake.cardSubs) fake.emit({ type: "cards_reset", subId, reason: "epoch_changed", epoch: fake.world.epoch } as { type: string });
  });
  await expect(page.getByText("Updating", { exact: true }).first()).toBeVisible();
  await expect(page.locator("[data-new-thread-hero]")).toHaveCount(0);
  await expect(page.locator("[data-thread-opening]")).toHaveText("Updating");
});

test("a narrow composer keeps the model name on one line and truncates it (gap G10, v1 ProviderModelPicker.tsx:284/:340)", async ({ page }) => {
  await open(page, "1NEM-1");
  const composer = page.locator("[data-goat2-composer]");
  // The name is the model button's last span (after the provider mark), found the same way with or without the fix.
  const label = composer.getByRole("button", { name: / model: / }).locator("span").last();
  const oneLine = async () => (await label.boundingBox())!.height;
  const wide = await oneLine();
  // The right panel (Browser) squeezes the composer like this: the footer gets narrower than its controls.
  await page.addStyleTag({ content: "[data-chat-composer-form] { max-width: 250px !important; }" });
  await expect.poll(async () => (await composer.locator("[data-chat-composer-form]").boundingBox())!.width).toBeLessThanOrEqual(250);
  expect(await oneLine()).toBe(wide);
  expect(await label.evaluate((el) => el.scrollWidth > el.clientWidth && getComputedStyle(el).textOverflow === "ellipsis")).toBe(true);
  // The chip stays inside the footer on one line.
  const footer = (await composer.locator("[data-chat-composer-footer]").boundingBox())!;
  const chip = (await composer.getByRole("button", { name: / model: / }).boundingBox())!;
  expect(chip.x + chip.width).toBeLessThanOrEqual(footer.x + footer.width);
  expect(chip.height).toBeLessThanOrEqual(30);
});

test("rail Inbox lists what waits on the person, counted per request; an item opens its thread, where the dock answers it (gap G6)", async ({ page }) => {
  await open(page, "1NEM-1");
  const railInbox = page.locator("[data-rail-inbox]");
  // 1NEM-1's open requests (structure/71 §5: one count per request): the Reviewer bot's decision, t-auth's approval and
  // t-csv's question. (Browser Hand's card waits on a sign-in but its demo log has no request line, so nothing is listed.)
  await expect(railInbox).toContainText("3");
  await expect(railInbox.getByRole("button", { name: "Inbox, 3 waiting on you" })).toBeVisible();
  await railInbox.getByRole("button").click();
  const inbox = page.locator("[data-goat2-inbox]");
  await expect(page.locator("[data-topbar]")).toContainText("Inbox");
  await expect(inbox.locator("[data-workspace-page-header]")).toHaveCount(0);
  await expect(inbox.getByText("Pending questions, approvals and decisions from threads.")).toBeVisible();
  const items = inbox.getByRole("list", { name: "Waiting on you" }).getByRole("button");
  await expect(items).toHaveCount(3);
  // v1 order: oldest first (the Reviewer's decision, then t-csv, then t-auth).
  expect(await items.evaluateAll((els) => els.map((e) => e.getAttribute("aria-label")?.split(":")[0]))).toEqual(["Reviewer", "Add CSV export to reports", "Fix flaky auth redirect test"]);
  // The inbox never answers (structure/71): no answer controls on the page.
  await expect(inbox.getByRole("button", { name: "Approve", exact: true })).toHaveCount(0);
  await page.screenshot({ path: "e2e/out/inbox.png" });
  // The bridge watches each waiting thread; answering one must not re-watch the others.
  const subscribes = async (threadId: string) => (await received(page, "subscribe_thread")).filter((f) => f.threadId === threadId).length;
  const before = { csv: await subscribes("t-csv"), reviewer: await subscribes("t-reviewer") };
  // An item opens its thread with the needs-you dock; answering there takes it out of the inbox.
  await items.nth(2).click();
  await expect(drawer(page)).toBeVisible();
  await drawer(page).getByRole("button", { name: "Approve", exact: true }).click();
  await expect.poll(() => received(page, "resolve_request")).toEqual([expect.objectContaining({ threadId: "t-auth", requestId: "req-e2e", outcome: "accept" })]);
  await expect(railInbox).toContainText("2");
  expect({ csv: await subscribes("t-csv"), reviewer: await subscribes("t-reviewer") }).toEqual(before);
  // Decisions are listed only in the rail Inbox (owner 2026-11-29): the thread sidebar has no decision row.
  await expect(page.locator("[data-thread-sidebar-list]").getByRole("link", { name: /decisions? waiting/ })).toHaveCount(0);
  await railInbox.click();
  await expect(items).toHaveCount(2);
  // A bot's own ask opens in bot home, where its chat docks it.
  await items.first().click();
  await expect(page.getByRole("button", { name: "Inbox, 2 waiting on you" })).not.toHaveAttribute("aria-current", "page");
  await expect(page.locator("[data-goat2-inbox]")).toHaveCount(0);
  await expect(page.getByText("Merge PR #7712 into main?").first()).toBeVisible();
});

test("an archived thread's open request stays in the inbox until it is answered (structure/71 §7)", async ({ page }) => {
  await open(page, "1NEM-1");
  await expect(page.locator("[data-rail-inbox]")).toContainText("3");
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const card = { ...fake.world.threads["t-csv"]!.card, archivedAt: "2026-11-28T15:40:00Z", cardSeq: 9500 };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
  });
  await page.locator("[data-rail-inbox]").getByRole("button").click();
  await expect(page.locator("[data-goat2-inbox]").getByRole("button", { name: /^Add CSV export to reports: Question/ })).toBeVisible();
  await expect(page.locator("[data-rail-inbox]")).toContainText("3");
});
test("thread sidebar top from v1: search, project filter and new thread; title search with v1's keys; Priority above Pinned (owner brief 2026-11-29)", async ({ page }) => {
  await open(page, "1NEM-1");
  const search = page.getByRole("combobox", { name: "Search threads" });
  await expect(search).toBeVisible();
  await expect(page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" })).toBeVisible();
  // The row spans the sidebar (v1 stacks it full width in SidebarGroup): its width is the wrapper's.
  const widths = await page.locator("[data-thread-sidebar-header] [data-slot=sidebar-wrapper]").evaluate((wrapper) =>
    [wrapper.getBoundingClientRect().width, (wrapper.firstElementChild as HTMLElement).getBoundingClientRect().width]);
  expect(widths[1]).toBeCloseTo(widths[0]!, 0);
  // No projects from the host yet: v1 shows no project filter.
  await expect(page.getByLabel("Filter threads by project", { exact: true })).toHaveCount(0);
  // Search lists v1's title matches in place of the list; Enter opens the highlighted one and clears the search.
  await search.fill("memory");
  const results = page.getByRole("listbox", { name: "Thread search results" });
  await expect(results.getByText("Investigate memory leak in worker")).toBeVisible();
  await expect(page.getByTestId("sidebar-priority-header")).toHaveCount(0);
  await search.press("Enter");
  await expect(search).toHaveValue("");
  await expect.poll(async () => (await received(page, "subscribe_thread")).map((f) => f.threadId)).toContain("t-mem");
  await search.fill("no such thread");
  await expect(page.getByRole("status").filter({ hasText: "No threads found" })).toBeVisible();
  await search.press("Escape");
  await expect(search).toHaveValue("");
  // v1's keys: the arrows move the highlight (aria-activedescendant names the result) and wrap.
  await search.fill("i");
  await expect(search).toHaveAttribute("aria-activedescendant", "sidebar-thread-search-result-0");
  await search.press("ArrowDown");
  await expect(search).toHaveAttribute("aria-activedescendant", "sidebar-thread-search-result-1");
  await search.press("ArrowUp");
  await search.press("ArrowUp");
  const count = await results.getByRole("option").count();
  await expect(search).toHaveAttribute("aria-activedescendant", `sidebar-thread-search-result-${count - 1}`);
  await search.press("Escape");
  await expect(page.getByTestId("sidebar-priority-header")).toBeVisible();
  // With projects, the project filter appears and scopes finished threads (active work stays listed).
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { projectSubs: Set<string>; emit: (f: unknown) => void } }).__goat2Fake;
    const at = "2026-11-29T00:00:00Z";
    const p = (id: string, title: string) => ({ id, title, workspaceRoot: "/Users/you/" + title, defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null });
    for (const subId of fake.projectSubs) fake.emit({ type: "projects", subId, projects: [p("api-server", "api-server"), p("web-dashboard", "web-dashboard")] });
  });
  // Open a finished api-server thread, then scope to web-dashboard: the person's own choice hides it (v1 widens only on a
  // route change), finished api-server work leaves, web-dashboard's stays, and active work stays under any filter
  // (v1 isInSidebarProjectScope): a running api-server thread remains.
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-cron"]').first().click();
  await page.getByLabel("Filter threads by project", { exact: true }).click();
  await page.getByRole("option", { name: "web-dashboard" }).click();
  await expect(page.getByLabel("Filter threads by project: web-dashboard", { exact: true })).toBeVisible();
  await expect(page.locator('[data-sidebar-row="goat2-local:t-copy"]').first()).toBeVisible();
  await expect(page.locator('[data-sidebar-row="goat2-local:t-cron"]')).toHaveCount(0);
  await expect(page.locator('[data-sidebar-row="goat2-local:t-mem"]').first()).toBeVisible();
  // A route change back to the hidden thread widens the scope so the open thread is listed (v1 resolveSidebarRouteReveal).
  await page.locator('[data-sidebar-row="goat2-local:t-copy"]').first().click();
  await page.locator("[data-thread-titlebar]").getByLabel("Go back").click();
  await expect(page.getByLabel("Filter threads by project", { exact: true })).toBeVisible();
  await expect(page.locator('[data-sidebar-row="goat2-local:t-cron"]').first()).toBeVisible();
  // Pinned comes after Priority (v1 Sidebar.tsx:3131-3208).
  await page.locator('[data-sidebar-row="goat2-local:t-copy"]').first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "Pin thread", exact: true }).click();
  await expect(page.getByTestId("sidebar-pinned-header")).toBeVisible();
  const order = await page.locator("[data-testid=sidebar-priority-header], [data-testid=sidebar-pinned-header]").evaluateAll((els) => els.map((el) => el.getAttribute("data-testid")));
  expect(order).toEqual(["sidebar-priority-header", "sidebar-pinned-header"]);
});
test("while the host refuses projects, the project filter shows v1's disabled state with the host's reason", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { projectSubs: Set<string>; emit: (f: unknown) => void } }).__goat2Fake;
    for (const subId of fake.projectSubs) fake.emit({ type: "error", subId, code: "not_available", message: "the projects module is not on this host yet" });
  });
  const filter = page.getByRole("button", { name: "Filter threads by project (unavailable: the projects module is not on this host yet)", exact: true });
  await expect(filter).toBeVisible();
  // The folder button itself is v1's disabled state; the reason shows on hover.
  await expect(filter.locator("button")).toBeDisabled();
  // The palette gives the host's projects refusal when a folder is submitted (P5-U G4 / G20 lifted CommandPalette).
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "Add project" }).click();
  const refusedPalette = page.getByTestId("command-palette");
  await refusedPalette.getByRole("option", { name: /Local folder/ }).click();
  await refusedPalette.getByRole("combobox").fill("/Users/you/project");
  await refusedPalette.getByRole("button", { name: /^(Create & )?Add/ }).click();
  await expect(page.getByText("Projects are not available yet: the projects module is not on this host yet").first()).toBeVisible();
  await page.keyboard.press("Escape");
  await filter.hover();
  await expect(page.getByText("Projects are not available yet: the projects module is not on this host yet")).toBeVisible();
});
test("new thread is v1's draft hero: no project, a chosen project as start_thread's folder, or start without a project (owner brief 2026-11-29)", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  const hero = page.locator("[data-new-thread-hero]");
  // No projects from the host: v1's no-project draft.
  await expect(hero.getByRole("heading")).toHaveText("What should we work on?");
  await page.getByLabel("Message", { exact: true }).fill("first");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() => received(page, "start_thread")).toHaveLength(1);
  expect((await received(page, "start_thread"))[0]!.cwd).toBeUndefined();
  expect((await received(page, "start_thread"))[0]!.projectId).toBeUndefined();
  // With projects: the newest is the default ("What should we build in <project>?"); choosing one makes its folder the
  // thread's cwd and applies its default model.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { projectSubs: Set<string>; emit: (f: unknown) => void } }).__goat2Fake;
    const at = "2026-11-29T00:00:00Z";
    const p = (id: string, updatedAt: string, defaultModelSelection: unknown) => ({ id, title: id, workspaceRoot: "/Users/you/" + id, defaultModelSelection, scripts: [], createdAt: at, updatedAt, deletedAt: null });
    for (const subId of fake.projectSubs) fake.emit({ type: "projects", subId, projects: [p("api-server", "2026-11-29T01:00:00Z", { instanceId: "codex", model: "gpt-6.1-terra" }), p("web-dashboard", "2026-11-29T00:30:00Z", { instanceId: "codex", model: "gpt-6-luna" })] });
  });
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await expect(hero.getByRole("heading")).toContainText("What should we build in");
  await expect(hero.locator("[data-draft-project-trigger]")).toContainText("api-server");
  // The default project's own default model applies to the fresh draft (v1 useHandleNewThread.ts:507-513).
  await expect(page.getByRole("button", { name: "New thread model: gpt-6.1-terra" })).toBeVisible();
  await hero.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "web-dashboard" }).click();
  await expect(hero.locator("[data-draft-project-trigger]")).toContainText("web-dashboard");
  await expect(page.getByRole("button", { name: "New thread model: gpt-6-luna" })).toBeVisible();
  // The person's own pick survives the host re-sending the same projects (a reconnect sends them again).
  await page.getByRole("button", { name: "New thread model: gpt-6-luna" }).click();
  await page.getByRole("dialog", { name: "Choose a model" }).getByRole("group", { name: "Codex · Personal" }).getByRole("button", { name: "GPT-6.1 Terra", exact: true }).click();
  await page.keyboard.press("Escape"); // the panel stays open after a pick (picker v2)
  await expect(page.getByRole("button", { name: "New thread model: gpt-6.1-terra" })).toBeVisible();
  // Re-send the same projects with only the chosen project's title changed, so the re-send is observable on screen.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { projectSubs: Set<string>; emit: (f: unknown) => void; world: { projects?: unknown[] } } }).__goat2Fake;
    const at = "2026-11-29T00:00:00Z";
    const p = (id: string, title: string, updatedAt: string, defaultModelSelection: unknown) => ({ id, title, workspaceRoot: "/Users/you/" + id, defaultModelSelection, scripts: [], createdAt: at, updatedAt, deletedAt: null });
    const projects = [p("api-server", "api-server", "2026-11-29T01:00:00Z", { instanceId: "codex", model: "gpt-6.1-terra" }), p("web-dashboard", "web-dashboard (renamed)", "2026-11-29T00:30:00Z", { instanceId: "codex", model: "gpt-6-luna" })];
    // The demo host knows them too, so start_thread's projectId is a project it has (it refuses an unknown one).
    fake.world.projects = projects;
    for (const subId of fake.projectSubs) fake.emit({ type: "projects", subId, projects });
  });
  await expect(hero.locator("[data-draft-project-trigger]")).toContainText("web-dashboard (renamed)");
  await expect(page.getByRole("button", { name: "New thread model: gpt-6.1-terra" })).toBeVisible();
  await page.getByRole("button", { name: "New thread model: gpt-6.1-terra" }).click();
  await page.getByRole("dialog", { name: "Choose a model" }).getByRole("group", { name: "Codex · Personal" }).getByRole("button", { name: "GPT-6 Luna", exact: true }).click();
  await page.getByLabel("Message", { exact: true }).fill("second");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() => received(page, "start_thread")).toHaveLength(2);
  // start_thread names the project (C5-22, P5-W goat2 0f9c7ad), so the host records it on the thread.
  expect((await received(page, "start_thread"))[1]).toMatchObject({ cwd: "/Users/you/web-dashboard", projectId: "web-dashboard", modelSelection: { instanceId: "codex", model: "gpt-6-luna" } });
  await expect.poll(() => page.evaluate(() => Object.values((window as unknown as { __goat2Fake: { world: { threads: Record<string, { card: { title: string; projectId: string | null } }> } } }).__goat2Fake.world.threads)
    .filter((t) => t.card.title === "second").map((t) => t.card.projectId))).toEqual(["web-dashboard"]);
  // "Add project" opens v1's command palette (e2e/add-project-palette.spec.ts drives browsing).
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await hero.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "Add project" }).click();
  await expect(page.getByTestId("command-palette")).toBeVisible();
  await page.keyboard.press("Escape");
  // "or start without a project" returns to the no-project draft: no cwd.
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await hero.getByRole("button", { name: "or start without a project" }).click();
  await expect(hero.getByRole("heading")).toHaveText("What should we work on?");
  await page.getByLabel("Message", { exact: true }).fill("third");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() => received(page, "start_thread")).toHaveLength(3);
  expect((await received(page, "start_thread"))[2]!.cwd).toBeUndefined();
  expect((await received(page, "start_thread"))[2]!.projectId).toBeUndefined();
});

test("new thread has v1's BranchToolbar and details card: New worktree goes out as a worktree strategy and the host makes the worktree (P5-W), refs and scripts answer from the host (owner brief 2026-11-29)", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { world: { projects: unknown[] }; projectSubs: Set<string>; emit: (f: unknown) => void } }).__goat2Fake;
    const at = "2026-11-29T00:00:00Z";
    fake.world.projects = [{ id: "api-server", title: "api-server", workspaceRoot: "/Users/you/api-server", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }];
    for (const subId of fake.projectSubs) fake.emit({ type: "projects", subId, projects: fake.world.projects });
  });
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  const toolbar = page.locator("[data-new-thread-toolbar]");
  const card = page.locator("[data-thread-panel-run-context]").locator("xpath=ancestor::*[@data-workspace-area='details'][1]");
  await expect(toolbar).toContainText("Local");
  await expect(toolbar).toContainText("Select ref");
  await expect(card).toContainText("Add project script");
  await expect(card).toContainText("Select ref");
  // The header's thread panel control (v1 PanelLayoutControls) hides and shows the inline card.
  const detailsToggle = page.getByRole("button", { name: "Toggle thread details panel" });
  await detailsToggle.click();
  await expect(page.locator("[data-thread-details-panel='inline']")).toHaveCount(0);
  // The default (Local, no ref) leaves the workspace to the host: no workspaceStrategy.
  await page.getByLabel("Message", { exact: true }).fill("on the checkout");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() => received(page, "start_thread")).toHaveLength(1);
  expect((await received(page, "start_thread"))[0]!.workspaceStrategy).toBeUndefined();
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  // The card hidden on the last draft opens again on the next one (v1 keys it by draft).
  await expect(page.locator("[data-thread-details-panel='inline']")).toHaveCount(1);
  // Select ref: this demo folder is not a repository (list_refs answers isRepo false); v1's picker shows its empty state (BranchPicker.tsx:194).
  await toolbar.getByText("Select ref").click();
  await expect(page.getByRole("status").filter({ hasText: "No refs found." })).toBeVisible();
  await page.keyboard.press("Escape");
  // New worktree (v1's workspace menu), then a send: start_thread carries the worktree strategy and the host's answer shows.
  await toolbar.locator("[data-composer-context-control]").filter({ hasText: "Local" }).first().click();
  await page.getByRole("menuitemradio", { name: "New worktree" }).click();
  await expect(toolbar).toContainText("New worktree");
  await page.getByLabel("Message", { exact: true }).fill("in a worktree");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() => received(page, "start_thread")).toHaveLength(2);
  // v1: New worktree starts from the remote by default (newWorktreesStartFromOrigin, useComposerSelection.ts:251-263).
  expect((await received(page, "start_thread"))[1]).toMatchObject({ cwd: "/Users/you/api-server", workspaceStrategy: { type: "worktree", baseRef: "HEAD", startFromOrigin: true } });
  // The host makes the worktree (P5-W): no refusal, and the new thread's card runs in a managed worktree.
  await expect(page.getByRole("alert").filter({ hasText: "Workspace strategy is not available." })).toHaveCount(0);
  await expect.poll(() => page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { world: { threads: Record<string, { card: { title: string; workspace?: { mode: string; managed: boolean } | null } }> } } }).__goat2Fake;
    return Object.values(fake.world.threads).find((t) => t.card.title === "in a worktree")?.card.workspace ?? null;
  })).toMatchObject({ mode: "worktree", managed: true });
  // The started thread is open now; the next steps use a new draft.
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await expect(card).toBeVisible();
  // Add project script through the host's project update.
  await card.getByRole("button", { name: "Add project script" }).click();
  const dialog = page.getByRole("dialog", { name: "Add Action" });
  await dialog.getByPlaceholder("Test", { exact: true }).fill("Test");
  await dialog.getByPlaceholder("bun test", { exact: true }).fill("pnpm test");
  await dialog.getByRole("button", { name: "Save action" }).click();
  await expect(dialog).toHaveCount(0);
  await expect.poll(() => received(page, "update_project")).toHaveLength(1);
  // A narrow window: the canvas cannot fit the card beside the chat, so the header control opens it as a popover.
  await page.setViewportSize({ width: 1100, height: 800 });
  await expect(page.locator("[data-thread-details-panel='inline']")).toHaveCount(0);
  await page.getByRole("button", { name: "Toggle thread details panel" }).click();
  await expect(page.getByRole("dialog").filter({ hasText: "Test" })).toBeVisible();
  await page.keyboard.press("Escape");
  // No project: v1 offers no workspace modes, refs or scripts for the scratch folder.
  await page.locator("[data-new-thread-hero]").getByRole("button", { name: "or start without a project" }).click();
  await expect(toolbar).not.toContainText("Select ref");
  await expect(page.getByText("Add project script")).toHaveCount(0);
});

test("the row menu is v1's thread menu: settle flips to un-settle, archive leaves the list and Settings › Archived threads brings it back", async ({ page }) => {
  await open(page, "1NEM-1");
  // t-copy is an idle thread in the folded Threads block.
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  const row = page.locator('[data-sidebar-row="goat2-local:t-copy"]').first();
  await row.click({ button: "right" });
  // The menu draws with v1's styles (P5-T Dev check on e2a1add82a90: drawn on <body>, outside [data-v1], it had no glass,
  // 150 px icons and ran off the window): it sits in the v1 portal root, has v1's glass border, icon-sized icons and fits.
  const menu = page.locator('[data-context-menu="true"]').first();
  await expect(menu).toBeVisible();
  expect(await menu.evaluate((el) => getComputedStyle(el).borderTopStyle)).toBe("solid");
  const icon = (await menu.locator("svg").first().boundingBox())!;
  expect(icon.width).toBeLessThanOrEqual(20);
  // The menu clamps itself into the window on the next frame.
  await expect.poll(async () => { const b = (await menu.boundingBox())!; return b.y + b.height; }).toBeLessThanOrEqual(page.viewportSize()!.height);
  await expect(page.getByRole("menuitem", { name: /Delete/ })).toBeInViewport();
  expect(await menu.evaluate((el) => el.closest("[data-v1-portal]") !== null)).toBe(true);
  // Commands without a host yet are shown, disabled, with the later-update note.
  await expect(page.getByRole("menuitem", { name: /Mark unread/ })).toHaveAttribute("aria-disabled", "true");
  await page.getByRole("menuitem", { name: "Settle thread", exact: true }).click();
  await expect.poll(() => received(page, "settle_thread")).toEqual([expect.objectContaining({ threadId: "t-copy" })]);
  await row.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Un-settle thread", exact: true }).click();
  await expect.poll(() => received(page, "unsettle_thread")).toEqual([expect.objectContaining({ threadId: "t-copy" })]);
  // The card is active again: the menu offers Settle.
  await row.click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Settle thread", exact: true })).toBeVisible();
  await page.getByRole("menuitem", { name: /^Archive/ }).click();
  await expect.poll(() => received(page, "archive_thread")).toEqual([expect.objectContaining({ threadId: "t-copy", archived: true })]);
  await expect(page.locator('[data-sidebar-row="goat2-local:t-copy"]')).toHaveCount(0);
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "General", exact: true }).click();
  await page.locator("[data-settings-nav]").getByRole("button", { name: "Archived threads" }).click();
  const archived = page.locator('[data-archived-thread="t-copy"]');
  await expect(archived).toContainText("Update onboarding copy");
  await archived.getByRole("button", { name: /^Unarchive/ }).click();
  await expect.poll(() => received(page, "archive_thread").then((f) => f.at(-1))).toEqual(expect.objectContaining({ threadId: "t-copy", archived: false }));
  await expect(archived).toHaveCount(0);
});

test("a fenced thread (the host stopped writing it) shows stopped: no Stop, no Working row, no queue (lane C C5-3)", async ({ page }) => {
  await open(page, "1OXX-1");
  const id = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
  await expect(page.getByLabel("Stop")).toBeVisible();
  await expect(page.getByText("Also add a regression test for the sidebar key change")).toBeVisible();
  // A message the host refused before the fence keeps its row.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { send: (f: { type: string; reqId?: string }) => void; emit: (f: unknown) => void } }).__goat2Fake;
    const send = fake.send.bind(fake);
    fake.send = (f) => {
      if (f.type === "send_input") fake.emit({ type: "command_result", reqId: f.reqId, ok: false, error: { code: "unavailable", reason: "internal", message: "The host could not write it.", retryable: true } });
      else send(f);
    };
  });
  await page.getByLabel("Message", { exact: true }).fill("refused before");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect(page.locator('[data-outbox="failed"]')).toBeVisible();
  const sentBefore = (await received(page, "send_input")).length;
  // The host republishes the card at the same cardSeq with fenced set (its other fields may be stale).
  await page.evaluate((threadId) => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const card = { ...fake.world.threads[threadId!]!.card, fenced: { at: new Date().toISOString(), reason: "log_write_failed" } };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
  }, id);
  await expect(page.locator("[data-thread-fenced]")).toContainText("This thread stopped writing. Restart GOAT to continue.");
  await expect(page.getByLabel("Stop")).toHaveCount(0);
  await expect(page.locator('[data-timeline-row-kind="working"]')).toHaveCount(0);
  await expect(page.getByText("Also add a regression test for the sidebar key change")).toHaveCount(0);
  // The host takes nothing for it: a message stays in the composer with the notice, and nothing is sent.
  await page.getByLabel("Message", { exact: true }).fill("are you there?");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect(page.getByLabel("Message", { exact: true })).toHaveText("are you there?");
  await expect(page.getByRole("alert").filter({ hasText: "This thread stopped writing" })).not.toHaveCount(0);
  // Resend does nothing while fenced: the row stays "Not sent" with its Delete.
  await page.locator('[data-outbox="failed"]').getByRole("button", { name: "Resend" }).click();
  await expect(page.locator('[data-outbox="failed"]').getByRole("button", { name: "Delete" })).toBeVisible();
  expect(await received(page, "send_input")).toHaveLength(sentBefore);
});

test("a failed workspace preparation shows no Working row and no Stop while its input waits, and the message stays (P5-W S7)", async ({ page }) => {
  await open(page, "1NEM-1");
  const tl = page.locator("[data-timeline=t-billing]");
  // The scene's running turn ends first: the thread is idle.
  await fakeAppend(page, "t-billing", { type: "run.finished", runId: "run-b2", outcome: "completed" });
  await expect(tl.locator('[data-timeline-row-kind="working"]')).toHaveCount(0);
  // The host admits the message to start the next run; the workspace is being prepared first.
  await fakeAppend(page, "t-billing", { type: "input.accepted", inputId: "in-prep", from: { kind: "user" }, mode: "followup", text: "make it in a worktree", clientRequestId: "c-prep", startsRun: true });
  await expect(tl.locator('[data-timeline-row-kind="working"]')).toHaveCount(1);
  // Preparation fails: no run exists and the card folds to queued (the input waits for Retry).
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const prev = fake.world.threads["t-billing"]!.card;
    const card = { ...prev, status: "queued", cardSeq: (prev.cardSeq as number) + 1,
      workspace: { mode: "worktree", root: "/Users/you/api-server", worktreePath: null, branch: null, baseRef: "HEAD", managed: true, preparation: "failed" } };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
  });
  await expect(tl.locator('[data-timeline-row-kind="working"]')).toHaveCount(0);
  await expect(page.getByLabel("Stop")).toHaveCount(0);
  await expect(tl).toContainText("make it in a worktree");
  // Retry: the host prepares again (preparing), and the waiting input is the starting run's again.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const prev = fake.world.threads["t-billing"]!.card;
    const card = { ...prev, status: "queued", cardSeq: (prev.cardSeq as number) + 2,
      workspace: { mode: "worktree", root: "/Users/you/api-server", worktreePath: null, branch: null, baseRef: "HEAD", managed: true, preparation: "preparing" } };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
  });
  await expect(tl.locator('[data-timeline-row-kind="working"]')).toHaveCount(1);
});

test("the bot chat shows messages and decision items only: tool work stays out and worker threads are in the right panel (owner 2026-11-30)", async ({ page }) => {
  await open(page, "2R-1");
  const chat = page.locator("[data-bot-timeline]");
  await expect(chat).toContainText("Finished reviewing opencodex #7712");
  await expect(chat).toContainText("Asked: Merge PR #7712 into main?");
  await expect(chat).toContainText("Routine On PR opened ran");
  // The bot ran a command: the thread view shows it, the bot chat does not.
  await fakeAppend(page, "t-reviewer", { type: "item.completed", runId: "run-r9", engineLocator: null,
    item: item("t-reviewer", "run-r9", "it-bot-cmd", T0, { type: "command_execution", input: "pnpm test --filter picker", exitCode: 0 }) });
  await fakeAppend(page, "t-reviewer", { type: "item.completed", runId: "run-r9", engineLocator: null,
    item: item("t-reviewer", "run-r9", "it-bot-after", T0, { type: "assistant_message", messageId: "m-bot-after", text: "Tests pass.", streaming: false }) });
  await expect(chat).toContainText("Tests pass.");
  // Its work rows are the two quiet system lines only (routine run, ask): no tool group, fold or thinking row.
  await expect(chat.locator('[data-timeline-row-kind="work"]')).toHaveCount(2);
  await expect(chat.locator('[data-timeline-row-kind="turn-fold"], [data-timeline-row-kind="thinking"], [data-timeline-row-kind="work-toggle"]')).toHaveCount(0);
  await expect(chat).not.toContainText("pnpm test --filter picker");
  // Worker threads: listed in the panel's Tasks, never as rows in the chat.
  await expect(page.locator("[data-child-row]")).toHaveCount(0);
  await expect(page.getByText("Review #7712").first()).toBeVisible();
});

test("a bot run that fails or is stopped shows its end and reason in the bot chat (cc-03 P1 on the bot chat filter)", async ({ page }) => {
  await open(page, "2R-1");
  const chat = page.locator("[data-bot-timeline]");
  await fakeAppend(page, "t-reviewer", { type: "run.started", runId: "run-fail", inputIds: [], generation: 9, engineRef: null });
  await fakeAppend(page, "t-reviewer", { type: "run.finished", runId: "run-fail", outcome: "failed", reason: "The usage limit was reached." });
  await expect(chat).toContainText("The usage limit was reached.");
  await fakeAppend(page, "t-reviewer", { type: "run.started", runId: "run-stop", inputIds: [], generation: 10, engineRef: null });
  await fakeAppend(page, "t-reviewer", { type: "run.finished", runId: "run-stop", outcome: "interrupted", reason: "Stopped by you." });
  await expect(chat).toContainText("Stopped by you.");
});

test("the bot home's Now strip lists what needs you first, at most three, and a card's Answer opens its thread (owner 2026-11-30)", async ({ page }) => {
  await open(page, "2R-1");
  const strip = page.locator("[data-now-strip]");
  const items = strip.locator("[data-now-item]");
  await expect(items).toHaveCount(3);
  await expect(items.first()).toHaveAttribute("data-now-item", "needs-you");
  await expect(strip.locator("[data-needs-you-dot]")).toHaveCount(3);
  // A thread's card opens that thread in thread mode.
  const thread = strip.locator('[data-now-item="needs-you"]', { hasText: "Which columns?" });
  const id = await thread.getAttribute("data-now-thread");
  // One control per needs-you card: its Answer button, named by the question (the card itself is not a button).
  expect(await thread.getAttribute("role")).toBeNull();
  await expect(page.getByRole("button", { name: /^Answer: Which columns/ })).toBeVisible();
  await thread.locator("[data-now-answer]").click();
  await expect(page.locator("[data-timeline]").first()).toHaveAttribute("data-timeline", id!);
});

test("the Now strip shows a running thread with Working when nothing needs you, and hides when nothing runs either (owner 2026-11-30)", async ({ page }) => {
  await open(page, "2R-1");
  const strip = page.locator("[data-now-strip]");
  await expect(strip.locator("[data-now-item]")).toHaveCount(3);
  // Everything that asked is answered, and one thread runs.
  const setStatus = (onlyRunning: string | null) => page.evaluate((runningId) => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    for (const t of Object.values(fake.world.threads)) {
      const card = { ...t.card, status: t.card.id === runningId ? "running" : "idle", needsYou: null, cardSeq: (t.card.cardSeq as number) + 100 };
      for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
    }
  }, onlyRunning);
  await setStatus("t-billing");
  await expect(strip.locator("[data-now-item]")).toHaveCount(1);
  const running = strip.locator('[data-now-item="running"]');
  await expect(running.locator("[data-now-working]")).toHaveText("Working");
  await expect(running).toHaveAttribute("data-now-thread", "t-billing");
  // With the run's start (lane C activeRunStartedAt), the time since it: "Working 3m".
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const t = fake.world.threads["t-billing"]!;
    const card = { ...t.card, status: "running", needsYou: null, activeRunStartedAt: new Date(Date.now() - 3 * 60_000).toISOString(), cardSeq: (t.card.cardSeq as number) + 200 };
    t.card = card; // the next update below builds on it
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
  });
  await expect(running.locator("[data-now-working]")).toHaveText("Working 3m");
  await setStatus(null);
  await expect(strip).toHaveCount(0);
});

test("a fenced bot thread takes nothing from bot home: the draft stays with the notice (lane C C5-3)", async ({ page }) => {
  await open(page, "2R-1");
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const card = { ...fake.world.threads["t-reviewer"]!.card, fenced: { at: new Date().toISOString(), reason: "log_write_failed" } };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
  });
  await expect(page.locator("[data-thread-fenced]")).toContainText("This thread stopped writing. Restart GOAT to continue.");
  const input = page.getByLabel("Message Reviewer");
  await input.fill("still there?");
  await input.press("Enter");
  await expect(input).toHaveText("still there?");
  expect(await received(page, "send_input")).toHaveLength(0);
});

test("New worktree takes its base from the host's refs (list_refs, lane R-REF): Select ref lists the project's branches and the pick goes out as baseRef", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { projectSubs: Set<string>; emit: (f: unknown) => void; world: { refs?: Record<string, unknown> } } }).__goat2Fake;
    const ref = (name: string, current: boolean, isDefault: boolean) => ({ name, current, isDefault, worktreePath: null });
    fake.world.refs = { "/Users/you/api-server": { refs: [ref("main", true, true), ref("feature/billing", false, false)], hasPrimaryRemote: true } };
    const at = "2026-11-29T00:00:00Z";
    for (const subId of fake.projectSubs) fake.emit({ type: "projects", subId, projects: [{ id: "api-server", title: "api-server", workspaceRoot: "/Users/you/api-server", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }] });
  });
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  const toolbar = page.locator("[data-new-thread-toolbar]");
  await toolbar.locator("[data-composer-context-control]").filter({ hasText: "Local" }).first().click();
  await page.getByRole("menuitemradio", { name: "New worktree" }).click();
  // v1 seeds the base from the checkout's current branch (here main, from the remote by default).
  const picker = toolbar.getByRole("combobox", { name: /^Branch:/ });
  await expect(picker).toHaveAccessibleName("Branch: From main (remote)");
  await picker.click();
  // v1's middle-truncated label splits the name for the accessibility tree ("feature/ billing").
  const featureRef = page.getByRole("option", { name: /^feature\/\s*billing$/ });
  await expect(featureRef).toBeVisible();
  await featureRef.click();
  await expect.poll(() => received(page, "list_refs")).not.toHaveLength(0);
  expect((await received(page, "list_refs"))[0]).toMatchObject({ cwd: "/Users/you/api-server" });
  await page.getByLabel("Message", { exact: true }).fill("from a branch");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() => received(page, "start_thread")).toHaveLength(1);
  expect((await received(page, "start_thread"))[0]).toMatchObject({ workspaceStrategy: { type: "worktree", baseRef: "feature/billing", startFromOrigin: true } });
});

test("New worktree follows the host's newWorktreesStartFromOrigin setting (lane C b48ce06): off sends startFromOrigin false", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { projectSubs: Set<string>; emit: (f: unknown) => void } }).__goat2Fake;
    const at = "2026-11-29T00:00:00Z";
    for (const subId of fake.projectSubs) fake.emit({ type: "projects", subId, projects: [{ id: "api-server", title: "api-server", workspaceRoot: "/Users/you/api-server", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }] });
  });
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  const toolbar = page.locator("[data-new-thread-toolbar]");
  await expect(toolbar).toContainText("Local");
  const settings = (value: boolean | undefined) => page.evaluate((v) => {
    const fake = (window as unknown as { __goat2Fake: { settingsSubs: Set<string>; emit: (f: unknown) => void } }).__goat2Fake;
    // An older host omits the field (v === undefined).
    for (const subId of fake.settingsSubs) fake.emit({ type: "settings", subId, settings: { goatBotAlerts: "needs_you", ...(v === undefined ? {} : { newWorktreesStartFromOrigin: v }) } });
  }, value);
  // The person turned the setting off: the host's settings feed now says false.
  await settings(false);
  await toolbar.locator("[data-composer-context-control]").filter({ hasText: "Local" }).first().click();
  await page.getByRole("menuitemradio", { name: "New worktree" }).click();
  await expect(toolbar).toContainText("New worktree");
  // Like v1, the value is read when New worktree is picked: turning the setting on now leaves this draft as it is.
  await settings(true);
  await page.getByLabel("Message", { exact: true }).fill("from local HEAD");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() => received(page, "start_thread")).toHaveLength(1);
  expect((await received(page, "start_thread"))[0]).toMatchObject({ workspaceStrategy: { type: "worktree", baseRef: "HEAD", startFromOrigin: false } });
  // A host that omits the field (older than C5-11) means v1's default, on, even after an earlier false. The started
  // thread is open now: in a new draft pick Local, then New worktree again.
  await settings(false);
  await settings(undefined);
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await toolbar.locator("[data-composer-context-control]").filter({ hasText: /Local|New worktree/ }).first().click();
  await page.getByRole("menuitemradio", { name: "Local" }).click();
  await expect(toolbar).toContainText("Local");
  await toolbar.locator("[data-composer-context-control]").filter({ hasText: "Local" }).first().click();
  await page.getByRole("menuitemradio", { name: "New worktree" }).click();
  await page.getByLabel("Message", { exact: true }).fill("older host");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() => received(page, "start_thread")).toHaveLength(2);
  expect((await received(page, "start_thread"))[1]).toMatchObject({ workspaceStrategy: { type: "worktree", startFromOrigin: true } });
});

test("a refused message's row stays on one line in a narrow chat column: Resend and Delete never wrap (P3-T S13 report)", async ({ page }) => {
  await open(page, "1NEM-1");
  const reason = "This session is open in the terminal. Close it or send from there.";
  await page.evaluate((message) => {
    const fake = (window as unknown as { __goat2Fake: { send: (f: { type: string; reqId?: string }) => void; emit: (f: unknown) => void } }).__goat2Fake;
    const send = fake.send.bind(fake);
    fake.send = (f) => {
      if (f.type === "send_input") fake.emit({ type: "command_result", reqId: f.reqId, ok: false, error: { code: "failed_precondition", reason: "not_allowed", message, retryable: false } });
      else send(f);
    };
  }, reason);
  await page.setViewportSize({ width: 760, height: 800 });
  await page.getByLabel("Message", { exact: true }).fill("Reply with the full list of files you changed in this run, one per line");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  const row = page.locator('[data-outbox="failed"]');
  await expect(row).toBeVisible();
  for (const name of ["Resend", "Delete"]) {
    const box = (await row.getByRole("button", { name, exact: true }).boundingBox())!;
    expect(box.height).toBeLessThan(20);
  }
  expect((await row.boundingBox())!.height).toBeLessThan(20);
});

test("an answer's single newlines render as line breaks, in the thread view and the bot chat (owner 2026-11-30, GOAT 2 delta to v1's Insight-only breaks)", async ({ page }) => {
  await open(page, "1NEM-1");
  const lines = Array.from({ length: 12 }, (_, i) => String(i + 1)).join("\n");
  await fakeAppend(page, "t-billing", { type: "item.completed", runId: "run-b2", engineLocator: null,
    item: item("t-billing", "run-b2", "it-lines", T0, { type: "assistant_message", messageId: "m-lines", text: lines, streaming: false }) });
  const answer = page.locator("[data-timeline=t-billing] p", { hasText: "12" }).last();
  await expect(answer.locator("br")).toHaveCount(11);
  // A blank line still makes a new paragraph, and markdown blocks keep their shape.
  await fakeAppend(page, "t-billing", { type: "item.completed", runId: "run-b2", engineLocator: null,
    item: item("t-billing", "run-b2", "it-paras", T0, { type: "assistant_message", messageId: "m-paras", text: "first\nline\n\n- a\n- b", streaming: false }) });
  const tl = page.locator("[data-timeline=t-billing]");
  await expect(tl.locator("p", { hasText: "first" }).last().locator("br")).toHaveCount(1);
  await expect(tl.locator("li", { hasText: /^a$/ }).last()).toBeVisible();
  // A table and a fenced code block render as before: cells stay cells, code keeps its newlines and gets no line breaks.
  await fakeAppend(page, "t-billing", { type: "item.completed", runId: "run-b2", engineLocator: null,
    item: item("t-billing", "run-b2", "it-blocks", T0, { type: "assistant_message", messageId: "m-blocks", text: "| k | v |\n| --- | --- |\n| one | 1 |\n| two | 2 |\n\n```ts\nconst a = 1;\nconst b = 2;\n```", streaming: false }) });
  const table = tl.locator("table", { hasText: "two" }).last();
  await expect(table.locator("tbody tr")).toHaveCount(2);
  await expect(table.locator("br")).toHaveCount(0);
  const code = tl.locator("pre", { hasText: "const b = 2;" }).last();
  await expect(code).toContainText("const a = 1;");
  await expect(code.locator("br")).toHaveCount(0);

  await open(page, "2R-1");
  await fakeAppend(page, "t-reviewer", { type: "item.completed", runId: "run-r9", engineLocator: null,
    item: item("t-reviewer", "run-r9", "it-bot-lines", T0, { type: "assistant_message", messageId: "m-bot-lines", text: "one\ntwo\nthree", streaming: false }) });
  await expect(page.locator("[data-bot-timeline] .chat-markdown p", { hasText: "three" }).last().locator("br")).toHaveCount(2);
});

test("an answer's single tildes stay literal, ~~double~~ still strikes, in the thread view and the bot chat (owner 2026-11-30, GOAT 2 delta to v1's GFM default)", async ({ page }) => {
  await open(page, "1NEM-1");
  const tl = page.locator("[data-timeline=t-billing]");
  await fakeAppend(page, "t-billing", { type: "item.completed", runId: "run-b2", engineLocator: null,
    item: item("t-billing", "run-b2", "it-tilde", T0, { type: "assistant_message", messageId: "m-tilde", text: "1만~2만 줄, 3~4일", streaming: false }) });
  const ranges = tl.locator("p", { hasText: "1만~2만 줄, 3~4일" }).last();
  await expect(ranges).toBeVisible();
  await expect(ranges.locator("del")).toHaveCount(0);
  await fakeAppend(page, "t-billing", { type: "item.completed", runId: "run-b2", engineLocator: null,
    item: item("t-billing", "run-b2", "it-strike", T0, { type: "assistant_message", messageId: "m-strike", text: "keep ~~gone~~ here, and 5~6 stays", streaming: false }) });
  const strike = tl.locator("p", { hasText: "5~6 stays" }).last();
  await expect(strike.locator("del")).toHaveText("gone");
  await expect(strike.locator("del")).toHaveCount(1);

  await open(page, "2R-1");
  await fakeAppend(page, "t-reviewer", { type: "item.completed", runId: "run-r9", engineLocator: null,
    item: item("t-reviewer", "run-r9", "it-bot-tilde", T0, { type: "assistant_message", messageId: "m-bot-tilde", text: "~12월이면 ~12일", streaming: false }) });
  const bot = page.locator("[data-bot-timeline] .chat-markdown p", { hasText: "~12월이면 ~12일" }).last();
  await expect(bot).toBeVisible();
  await expect(bot.locator("del")).toHaveCount(0);
});

test("the rail's account avatar replaces the settings gear: its menu opens each live Settings section and shows the build (owner 2026-11-30)", async ({ page }) => {
  await open(page, "2R-1");
  const avatar = page.getByRole("button", { name: "Account and settings" });
  await expect(avatar).toBeVisible();
  await expect(page.getByRole("button", { name: "Settings", exact: true })).toHaveCount(0);
  await avatar.click();
  await expect(page.getByRole("menuitem", { name: "General", exact: true })).toBeVisible();
  const items = await page.getByRole("menuitem").allTextContents();
  expect(items).toEqual(["General", "Notifications", "Providers", "Bots", "Machines", "Projects", "Archived threads", "Demo"]);
  await expect(page.getByRole("menuitem", { name: "Demo" })).toHaveAttribute("aria-disabled", "true");
  await page.getByRole("menuitem", { name: "Notifications", exact: true }).click();
  await expect(page.locator('[data-settings-page="notifications"]')).toBeVisible();
  await expect(avatar).toHaveAttribute("aria-current", "page");
  // Every section opens its own page: the Settings nav marks it current.
  for (const label of ["General", "Notifications", "Providers", "Bots", "Machines", "Projects", "Archived threads"]) {
    await avatar.click();
    await page.getByRole("menuitem", { name: label, exact: true }).click();
    await expect(page.locator("[data-settings-nav]").getByRole("button", { name: label, exact: true })).toHaveAttribute("aria-current", "page");
  }
  // Keyboard: Enter opens the menu, arrows move, Escape closes it and focus goes back to the avatar; Enter on an item opens it.
  await avatar.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("menu")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  await expect(avatar).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("menu")).toBeVisible();
  // Opened from the keyboard, the menu focuses its first item (wait for it: a busy machine can be slower than the keys).
  await expect(page.getByRole("menuitem", { name: "General", exact: true })).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(page.getByRole("menuitem", { name: "Notifications", exact: true })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.locator("[data-settings-nav]").getByRole("button", { name: "Notifications", exact: true })).toHaveAttribute("aria-current", "page");
});

test("Priority lists 50 rows and pages the rest with Show 50 more; its header counts them all (mesh-30, GOAT 2 difference)", async ({ page }) => {
  await open(page, "1NEM-1");
  const priorityHeader = page.getByTestId("sidebar-priority-header");
  await expect(priorityHeader).toBeVisible();
  const before = Number((await priorityHeader.textContent())?.match(/\d+/)?.[0] ?? "0");
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const base = fake.world.threads["t-billing"]!.card;
    for (let i = 0; i < 120; i++) {
      const card = { ...base, id: "t-run-" + i, title: "Running " + i, status: "running", needsYou: null, parent: null, pinnedAt: undefined, cardSeq: 10000 + i, updatedAt: new Date(Date.UTC(2026, 10, 30, 0, 0, i)).toISOString() };
      for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
    }
  });
  await expect(priorityHeader).toContainText(String(before + 120));
  const priorityRows = page.locator('[data-goat2-thread-list] [data-testid=sidebar-row-card][data-sidebar-row]');
  const more = page.locator('[data-sidebar-row="priority:more"]');
  await expect(more).toHaveText("Show 50 more");
  const shownFirst = await priorityRows.count();
  await more.click();
  await expect(priorityRows).toHaveCount(shownFirst + 50);
  // The rest is one short page (the open thread is always listed, so it is never counted as hidden); it then goes.
  await expect(more).toHaveText(/^Show \d+ more$/);
  const rest = Number((await more.textContent())!.match(/\d+/)![0]);
  expect(rest).toBeLessThan(50);
  await more.click();
  await expect(priorityRows).toHaveCount(shownFirst + 50 + rest);
  await expect(more).toHaveCount(0);
});

test("the thread sidebar draws new cards at most every 100 ms through ThreadMode, whose callbacks change on every render (mesh-30 review P1)", async ({ page }) => {
  await page.addInitScript(() => {
    const commits: number[] = [];
    (window as unknown as { __commits: number[] }).__commits = commits;
    (globalThis as { __goat2Perf?: unknown }).__goat2Perf = (name: string) => { if (name === "cards_committed") commits.push(performance.now()); };
  });
  await open(page, "1NEM-1");
  await expect(page.locator("[data-goat2-thread-list]")).toBeVisible();
  await page.waitForTimeout(300);
  const commits = await page.evaluate(async () => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const log = (window as unknown as { __commits: number[] }).__commits;
    const base = fake.world.threads["t-billing"]!.card;
    const from = log.length;
    // 30 card changes 10 ms apart (each one a store publish and a ThreadMode render with new callbacks).
    for (let i = 0; i < 30; i++) {
      const card = { ...base, title: "Billing " + i, cardSeq: 20000 + i };
      for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
      await new Promise((r) => setTimeout(r, 10));
    }
    await new Promise((r) => setTimeout(r, 250));
    return log.slice(from);
  });
  // About 300 ms of changes: at most one draw per 100 ms, plus the leading and the trailing one.
  expect(commits.length).toBeGreaterThanOrEqual(2);
  expect(commits.length).toBeLessThanOrEqual(6);
  // The last change is drawn.
  await expect(page.locator('[data-sidebar-row="goat2-local:t-billing"]')).toContainText("Billing 29");
});

test("a read that settles while the window is hidden still takes its row out of Priority (mesh-30 review round 2 P1)", async ({ page }) => {
  await open(page, "1NEM-1");
  await addChildCard(page, { id: "t-done", title: "Finished elsewhere", parent: null, status: "idle", latestAnswerExcerpt: "All done.", unread: true });
  await addChildCard(page, { id: "t-done2", title: "Also finished", parent: null, status: "idle", latestAnswerExcerpt: "Done too.", unread: true, cardSeq: 9001 });
  const row = page.locator('[data-sidebar-row="goat2-local:t-done"]');
  const row2 = page.locator('[data-sidebar-row="goat2-local:t-done2"]');
  await expect(row).toBeVisible();
  await expect(row2).toBeVisible();
  // mark_read answers half a second late, so the reads (one row after the other, as v1 visits them) are still settling
  // when the window hides: the second row's read mark arrives while it is hidden.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { send: (f: { type: string }) => void } }).__goat2Fake;
    const send = fake.send.bind(fake);
    fake.send = (f) => { if (f.type === "mark_read") setTimeout(() => send(f), 500); else send(f); };
  });
  const setHidden = (hidden: boolean) => page.evaluate((h) => {
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => (h ? "hidden" : "visible") });
    document.dispatchEvent(new Event("visibilitychange"));
  }, hidden);
  await page.getByRole("button", { name: "Clear read threads" }).click();
  await setHidden(true);
  await expect.poll(() => received(page, "mark_read").then((f) => f.map((x) => x.threadId)), { timeout: 5000 }).toEqual(expect.arrayContaining(["t-done", "t-done2"]));
  await page.waitForTimeout(800);
  await setHidden(false);
  await expect(row).toHaveCount(0);
  await expect(row2).toHaveCount(0);
});

test("Regenerate title in the row menu asks the host and the row takes the new title (v1 Sidebar regenerate-title)", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  const row = page.locator('[data-sidebar-row="goat2-local:t-copy"]').first();
  await row.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Regenerate title", exact: true }).click();
  await expect.poll(() => received(page, "regenerate_thread_title")).toEqual([expect.objectContaining({ threadId: "t-copy" })]);
  // The demo host renames to "New conversation" once its generation finishes.
  await expect(page.locator('[data-sidebar-row="goat2-local:t-copy"]').first()).toContainText("New conversation");
});

test("Delete in the row menu asks v1's question, then the host deletes the thread and its row goes", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"]').first().click({ button: "right" });
  await page.getByRole("menuitem", { name: /^Delete/ }).click();
  // v1's question in GOAT 2's in-app confirm (ConfirmDialogHost: the question line is the title).
  const question = page.getByRole("alertdialog");
  await expect(question.getByRole("heading")).toHaveText('Delete thread "Update onboarding copy"?');
  await expect(question).toContainText("This permanently clears conversation history for this thread.");
  expect(await received(page, "delete_thread")).toEqual([]);
  await question.getByRole("button", { name: "Confirm" }).click();
  await expect.poll(() => received(page, "delete_thread")).toEqual([expect.objectContaining({ threadId: "t-copy" })]);
  await expect(page.locator('[data-sidebar-row="goat2-local:t-copy"]')).toHaveCount(0);
});

test("Delete stays when the question is declined", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"]').first().click({ button: "right" });
  await page.getByRole("menuitem", { name: /^Delete/ }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByRole("alertdialog")).toHaveCount(0);
  await expect(page.locator('[data-sidebar-row="goat2-local:t-copy"]').first()).toBeVisible();
  expect(await received(page, "delete_thread")).toEqual([]);
});

test("a delete answered late leaves whatever thread the person opened meanwhile", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.clock.setFixedTime(new Date(2026, 10, 28, 15, 41, 0));
  await page.goto("/?fake=1NEM-1&latency=600");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  const copy = page.locator('[data-sidebar-row="goat2-local:t-copy"]').first();
  await copy.click();
  await expect(page.locator("[data-timeline]").first()).toHaveAttribute("data-timeline", "t-copy");
  await copy.click({ button: "right" });
  await page.getByRole("menuitem", { name: /^Delete/ }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Confirm" }).click();
  // While the host has not answered yet, the person opens another thread.
  const other = page.locator('[data-sidebar-row="goat2-local:t-mem"]').first();
  await other.click();
  await expect(page.locator('[data-sidebar-row="goat2-local:t-copy"]')).toHaveCount(0);
  await expect(page.locator("[data-timeline]").first()).toHaveAttribute("data-timeline", "t-mem");
});

test("a remote machine's cards_reset keeps its open thread opening, never the new-thread hero, until the card is back (R-D review P1)", async ({ page }) => {
  await open(page, "1NEM-1");
  const hero = page.locator("[data-new-thread-hero]");
  const threadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
  expect(threadId).not.toBeNull();
  // The open thread lives on machine m2 (a remote card, R-D).
  await page.evaluate((id) => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const card = { ...fake.world.threads[id!]!.card, machine: { nodeId: "m2", name: "Studio" }, cardSeq: 5000 };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
  }, threadId);
  await expect(page.locator("[data-thread-opening]")).toHaveCount(0);
  // m2's projection starts over: its cards go, the local ones stay, and its fresh cards come later.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { epoch: string }; emit: (f: unknown) => void } }).__goat2Fake;
    for (const subId of fake.cardSubs) fake.emit({ type: "cards_reset", subId, reason: "epoch_changed", epoch: "m2-b", machine: { nodeId: "m2", name: "Studio" } });
  });
  await expect(page.locator("[data-thread-opening]")).toHaveText("Updating");
  await page.waitForTimeout(400);
  await expect(hero).toHaveCount(0);
  await page.evaluate((id) => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { epoch: string; threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const card = { ...fake.world.threads[id!]!.card, machine: { nodeId: "m2", name: "Studio" }, cardSeq: 1 };
    for (const subId of fake.cardSubs) {
      fake.emit({ type: "card_changed", subId, card });
      fake.emit({ type: "cards_caught_up", subId, cursor: { epoch: fake.world.epoch, cardSeq: 100, remotes: [{ nodeId: "m2", epoch: "m2-b", cardSeq: 1 }] } });
    }
  }, threadId);
  await expect(page.locator("[data-thread-opening]")).toHaveCount(0);
  await expect(hero).toHaveCount(0);
  await expect(page.locator("[data-timeline]").first()).toHaveAttribute("data-timeline", threadId!);
});

test("the composer's context ring sits before the model chip, as in v1 (ComposerControlsBar.tsx:325-326)", async ({ page }) => {
  const ringBeforeChip = async (chipName: RegExp) => {
    const composer = page.locator("[data-goat2-composer]").last();
    const ring = composer.getByRole("button", { name: /^Context window/ });
    const chip = composer.locator("[data-chat-composer-footer]").getByRole("button", { name: chipName }).first();
    await expect(ring).toBeVisible();
    await expect(chip).toBeVisible();
    const [r, c] = [await ring.boundingBox(), await chip.boundingBox()];
    expect(r!.x + r!.width).toBeLessThanOrEqual(c!.x);
  };
  await open(page, "1NEM-1");
  await page.locator('[data-sidebar-row="goat2-local:t-billing"]').first().click();
  await ringBeforeChip(/model/i);
  await open(page, "2R-1");
  await page.locator("[data-bot-row=standup]").click();
  await expect(page.getByLabel("Message Standup")).toBeVisible();
  await ringBeforeChip(/Standup model/);
});
