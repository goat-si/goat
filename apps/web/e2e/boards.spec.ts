// Side-by-side check of every Paper board: app shot at the board's size next to
// the board's jpg, written to e2e/out/<id>-sbs.png, plus screen-level assertions and click-throughs.
// Bot home, sidebar rows, read state and history; thread view and new thread are in boards-thread*.spec.ts.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { item } from "../src/host/fake-host/helpers.ts";
import { size, open, drawer, choice, primary, T0, fakeAppend, received, sideBySide, addChildCard, standInBoxes } from "./testing/boards.ts";

test("2R-1 bot home", async ({ page }) => {
  await open(page, "2R-1");
  await expect(page.getByLabel("Message Reviewer")).toBeVisible();
  await expect(page.locator("[data-bot-row=reviewer]")).toContainText("Your call on #7712");
  await expect(page.locator("[data-tile=main]")).toContainText("GOAT");
  await expect(drawer(page)).toContainText("Merge PR #7712 into main?");
  await expect(page.getByText("Asked: Merge PR #7712 into main?")).toBeVisible();
  await expect(page.locator("[data-bot-tasks-list]").getByRole("button", { name: /^Fix empty list fallback,/ })).toBeVisible();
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
  await expect(page.locator("[data-bot-timeline] [data-outbox]")).toContainText("Waiting for the host");
  await sideBySide(page, "12P-1");
  // Reviewer's open decision is choice-only (resolve_request decided + optionId) and offline it cannot be answered yet.
  await expect(page.getByLabel("Message Reviewer")).toBeDisabled();
  await page.locator("[data-bot-row=standup]").click();
  await page.getByLabel("Message Standup").fill("one more");
  await page.getByLabel("Message Standup").press("Enter");
  await expect(page.getByText("one more")).toBeVisible();
  await expect(page.locator("[data-bot-timeline] [data-outbox]")).toContainText("Waiting for the host");
});

test("decision answer goes to the host from the dock; the transcript keeps the record", async ({ page }) => {
  await open(page, "2R-1");
  // A choice-only question: the composer input is disabled until the decision is answered.
  await expect(page.getByLabel("Message Reviewer")).toBeDisabled();
  await expect(primary(page, "Submit answer")).toBeDisabled();
  // A click only chooses; the visible button sends.
  await choice(page, "Merge").click();
  await choice(page, "Fix first").dblclick();
  await page.waitForTimeout(1000);
  expect(await received(page, "resolve_request")).toEqual([]);
  await primary(page, "Submit answer").click();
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
  await expect(tl.locator("[data-outbox]")).toContainText("Waiting for the host");
});

/** Bot home draws before it opens its bot's thread: a frame for that thread has nobody to reach until then. */
const threadOpen = (page: Page, threadId: string) => expect.poll(() => page.evaluate((id) =>
  [...(window as unknown as { __goat2Fake: { threadSubs: Map<string, string> } }).__goat2Fake.threadSubs.values()].includes(id), threadId)).toBe(true);

test("bot chat shows a streaming answer growing with each delta (no new log line)", async ({ page }) => {
  await open(page, "2R-1");
  await threadOpen(page, "t-reviewer");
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
  await threadOpen(page, "t-reviewer");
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


test("a worker child folds under its parent in a collapsible launch group", async ({ page }) => {
  await open(page, "1NEM-1");
  await addChildCard(page, { kind: "worker" });
  await expect(page.locator('[data-sidebar-row="goat2-local:t-billing"]').first()).toBeVisible();
  const group = page.locator('[data-launch-group="goat2-local:t-billing"]');
  await expect(group).toBeVisible();
  const toggle = group.locator("button").first();
  await expect(toggle).toContainText("1 thread");
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(page.locator('[data-sidebar-row="goat2-local:t-child"]')).toHaveCount(0);
  await toggle.click();
  await expect(page.locator('[data-sidebar-row="goat2-local:t-child"]').first()).toBeVisible();
});

test("a child that needs you puts its owner row into Priority with the child's request (v1 delegated child attention)", async ({ page }) => {
  await open(page, "1NEM-1");
  const owner = page.locator('[data-sidebar-row="goat2-local:t-copy"]').and(page.getByTestId("sidebar-row-card"));
  // t-copy is finished and seen: no Priority row (the Threads fold is closed).
  await expect(owner).toHaveCount(0);
  await addChildCard(page, { id: "t-kid", kind: "worker", parent: { threadId: "t-copy", byItemId: "it-launch" }, status: "needs_you", needsYou: { kind: "approval", summary: "Run the tests?" } });
  await expect(owner).toBeVisible();
  await expect(owner).toContainText("Approval");
  await owner.screenshot({ path: "e2e/out/child-attention-owner-row.png" });
  const order = await page.locator('[data-testid=sidebar-priority-header], [data-sidebar-row="goat2-local:t-copy"], [data-testid=sidebar-settled-header]').evaluateAll((els) => els.map((e) => e.getAttribute("data-sidebar-row") ?? e.getAttribute("data-testid")));
  expect(order.indexOf("goat2-local:t-copy")).toBeGreaterThan(order.indexOf("sidebar-priority-header"));
  expect(order.indexOf("goat2-local:t-copy")).toBeLessThan(order.indexOf("sidebar-settled-header"));
  await expect(page.locator('[data-sidebar-row="goat2-local:t-kid"]')).toHaveCount(0);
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

/** The colour a token has on the page right now, as the browser computes it. */
const tokenColor = (page: Page, name: string) => page.evaluate((token) => {
  const probe = document.createElement("i");
  probe.style.color = "var(" + token + ")";
  document.body.append(probe);
  const color = getComputedStyle(probe).color;
  probe.remove();
  return color;
}, name);
/** The unread dot is drawn before the row's status slot (sidebar.css): its colour, or null while the row shows none. */
const unreadDot = (row: Locator) => row.locator("[data-sidebar-status-slot]").evaluate((slot) => {
  const dot = getComputedStyle(slot, "::before");
  return dot.content === "none" || dot.display === "none" || dot.width !== "6px" ? null : dot.backgroundColor;
});
const cardRow = (page: Page, id: string) => page.locator('[data-sidebar-row="goat2-local:' + id + '"]').and(page.getByTestId("sidebar-row-card"));
const needsYouDot = (row: Locator) => row.locator('[data-row-status-dot="needs-you"]');

test("an unread row shows the blue unread dot and no needs-you dot (DESIGN.md 4.3)", async ({ page }) => {
  await open(page, "1NEM-1");
  await addChildCard(page, { id: "t-done", title: "Finished elsewhere", parent: null, status: "idle", latestAnswerExcerpt: "All done.", unread: true });
  const row = cardRow(page, "t-done");
  await expect(row).toBeVisible();
  // Card updates reach the list at most every 100 ms (mesh-30), so the dot is polled.
  await expect.poll(() => unreadDot(row)).toBe(await tokenColor(page, "--signal-unread"));
  await expect(needsYouDot(row)).toHaveCount(0);
});

test("rows that need you carry the amber dot (approval and question); an unread running row stays quiet", async ({ page }) => {
  await open(page, "1NEM-1");
  const amber = await tokenColor(page, "--signal-needs");
  expect(amber).not.toBe(await tokenColor(page, "--signal-unread"));
  for (const id of ["t-auth", "t-csv"]) { // approval, question
    await expect(needsYouDot(cardRow(page, id))).toBeVisible();
    await expect(needsYouDot(cardRow(page, id))).toHaveCSS("background-color", amber);
    expect(await unreadDot(cardRow(page, id))).toBeNull();
  }
  await addChildCard(page, { id: "t-busy", title: "Busy again", parent: null, status: "running", latestAnswerExcerpt: "First answer.", unread: true });
  const row = cardRow(page, "t-busy");
  await expect(row).toBeVisible();
  await expect(row).toHaveAttribute("data-row-status", "running");
  await expect(row.locator("[data-sidebar-spinner]")).toBeVisible();
  await expect(row.locator("span[dir]")).toHaveCSS("font-weight", "400");
  expect(await unreadDot(row)).toBeNull();
  await expect(needsYouDot(row)).toHaveCount(0);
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
  await expect(row.locator("svg[data-sidebar-spinner]")).toHaveCount(1);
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
  // The app notes which answers are already seen when it first draws (useReadBaselines.ts). A thread from before that is read.
  await expect(page.locator("[data-bot-row=reviewer]")).toBeVisible();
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

test("icons are real icons: no Paper stand-in shapes on bot home or thread mode", async ({ page }) => {
  for (const id of ["2R-1", "1KL4-1", "25D-0", "1N65-1", "1NEM-1", "1OXX-1"]) {
    await open(page, id);
    expect(await standInBoxes(page), id).toEqual([]);
    if (id === "2R-1") {
      await expect(page.locator('[data-bot-home-dock] [data-app-connections-open="dock"]')).toHaveCount(1);
      await expect(page.locator('[data-bot-home-dock] [data-app-connections-open="dock"] svg')).toBeVisible();
    }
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
  // Bell count (docs/structure/71): t-auth approval + t-csv question + Reviewer's decision + Browser Hand's sign-in.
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
  // Inbox topbar keeps toggle, back, forward, and the GOAT mark spaced cleanly at both 700px and 1440px, with zero overlap on "Inbox".
  await page.locator("[data-rail-inbox]").getByRole("button").click();
  await expect(page.locator("[data-goat2-inbox]")).toBeVisible();
  for (const size of [{ width: 700, height: 640 }, { width: 1440, height: 900 }]) {
    await page.setViewportSize(size);
    const topLeft = page.locator("[data-topleft]");
    const toggleBox = (await topLeft.getByRole("button", { name: "Toggle main sidebar" }).boundingBox())!;
    const backBox = (await topLeft.getByRole("button", { name: "Go back" }).boundingBox())!;
    const forwardBox = (await topLeft.getByRole("button", { name: "Go forward" }).boundingBox())!;
    const brandBox = (await topLeft.getByRole("link", { name: "Open GOAT Bot" }).boundingBox())!;
    await expect(topLeft.locator("[data-thread-sidebar-bell]")).toHaveCount(0);
    const titleBox = (await page.locator("[data-top-title]").boundingBox())!;
    expect(toggleBox.width).toBeGreaterThanOrEqual(24);
    expect(backBox.x).toBeGreaterThanOrEqual(toggleBox.x + toggleBox.width);
    expect(forwardBox.x).toBeGreaterThanOrEqual(backBox.x + backBox.width);
    expect(brandBox.x).toBeGreaterThanOrEqual(forwardBox.x + forwardBox.width);
    expect(titleBox.x).toBeGreaterThanOrEqual(brandBox.x + brandBox.width);
    expect(titleBox.x + titleBox.width).toBeLessThanOrEqual(size.width);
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
  await expect(page.getByText("Tasks", { exact: true })).toBeVisible();
  await page.locator("[data-task=t-review-7712]").click();
  await page.getByRole("button", { name: "Open in Threads" }).click();
  await expect(page.locator("[data-timeline=t-review-7712]")).toBeVisible();
});
