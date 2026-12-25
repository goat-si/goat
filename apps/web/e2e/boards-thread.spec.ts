// Paper board checks for the thread view: the needs-you dock, queued messages, guards, pins, snoozes and the
// thread composer (split from boards.spec.ts; shared helpers in testing/boards.ts).
import { expect, test } from "@playwright/test";
import { item } from "../src/host/fake-host/helpers.ts";
import { open, drawer, choice, primary, T0, fakeAppend, received } from "./testing/boards.ts";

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
  // The last question's choice waits for the button.
  await choice(page, "Comma").click();
  await page.waitForTimeout(1000);
  await expect(drawer(page)).toContainText("3/3");
  await primary(page, "Submit answers").click();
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
  await primary(page, "Submit answers").click();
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
  // The message field takes text here, and still the focus stays on the chosen option: the next Enter sends it.
  await page.waitForTimeout(1000);
  await expect(box).toBeEnabled();
  await expect(choice(page, "release")).toBeFocused();
  expect(await received(page, "resolve_request")).toEqual([]);
  await page.keyboard.press("Enter");
  await expect(drawer(page)).toHaveCount(0);
  expect(await received(page, "resolve_request")).toHaveLength(1);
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
  // Snoozed threads fold into a single bottom "Snoozed · N" row inside Threads, collapsed by default.
  const header = page.getByTestId("sidebar-snoozed-header");
  await expect(header).toContainText("Snoozed · 1");
  const order = await page.locator("[data-testid=sidebar-snoozed-header], [data-testid=sidebar-settled-header]").evaluateAll((els) => els.map((el) => el.getAttribute("data-testid")));
  expect(order).toEqual(["sidebar-settled-header", "sidebar-snoozed-header"]);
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

test("thread composer is v1's footer: one model control (picker v2), live attach button, runtime mode changes the thread", async ({ page }) => {
  await open(page, "1NEM-1");
  const composer = page.locator("[data-goat2-composer]");
  // Gap G5 + picker v2 (Jun 2026-11-30): one model control that also carries the effort; no separate effort control.
  await expect(composer.getByRole("button", { name: / model: / })).toHaveCount(1);
  await expect(composer.getByRole("button", { name: / reasoning:/ })).toHaveCount(0);
  await expect(composer.locator('[data-planned="runtime-picker-change"]')).toHaveCount(0);
  await expect(composer.locator('[data-planned="attachments"]')).toHaveCount(0);
  await expect(composer.locator('[data-composer-attach="true"] button[aria-label="Attach files"]')).toHaveCount(1);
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
    // discipline-allow: test-fixed-sleep moved from boards.spec.ts: simulates a slow host in the fake, no child process or deadline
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
  // 1NEM-1's open requests (docs/structure/71 §5: one count per request): the Reviewer bot's decision, t-auth's approval and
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
  // The inbox never answers (docs/structure/71): no answer controls on the page.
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

test("an archived thread's open request stays in the inbox until it is answered (docs/structure/71 §7)", async ({ page }) => {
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
    for (const subId of fake.projectSubs) fake.emit({ type: "error", subId, code: "not_available", message: "projects.json is already open in another GOAT host" });
  });
  const filter = page.getByRole("button", { name: "Filter threads by project (unavailable: projects.json is already open in another GOAT host)", exact: true });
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
  await expect(page.getByText("Projects are unavailable: projects.json is already open in another GOAT host").first()).toBeVisible();
  await page.keyboard.press("Escape");
  await filter.hover();
  await expect(page.getByText("Projects are unavailable: projects.json is already open in another GOAT host")).toBeVisible();
});
test("new thread is v1's draft hero: no project, a chosen project as start_thread's folder, or start without a project (owner brief 2026-11-29)", async ({ page }) => {
  await open(page, "1NEM-1");
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  const hero = page.locator("[data-new-thread-hero]");
  // No projects from the host: v1's no-project draft.
  await expect(hero.getByRole("heading")).toHaveText("What do you need done?");
  await page.getByLabel("Message", { exact: true }).fill("first");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() => received(page, "start_thread")).toHaveLength(1);
  expect((await received(page, "start_thread"))[0]!.cwd).toBeUndefined();
  expect((await received(page, "start_thread"))[0]!.projectId).toBeUndefined();
  // With projects: the newest is the default ("What do you need done in <project>?"); choosing one makes its folder the
  // thread's cwd and applies its default model.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { projectSubs: Set<string>; emit: (f: unknown) => void } }).__goat2Fake;
    const at = "2026-11-29T00:00:00Z";
    const p = (id: string, updatedAt: string, defaultModelSelection: unknown) => ({ id, title: id, workspaceRoot: "/Users/you/" + id, defaultModelSelection, scripts: [], createdAt: at, updatedAt, deletedAt: null });
    for (const subId of fake.projectSubs) fake.emit({ type: "projects", subId, projects: [p("api-server", "2026-11-29T01:00:00Z", { instanceId: "codex", model: "gpt-6.1-terra" }), p("web-dashboard", "2026-11-29T00:30:00Z", { instanceId: "codex", model: "gpt-6-luna" })] });
  });
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await expect(hero.getByRole("heading")).toContainText("What do you need done in");
  await expect(hero.locator("[data-draft-project-trigger]")).toContainText("api-server");
  // The default project's own default model applies to the fresh draft (v1 useHandleNewThread.ts:507-513).
  await expect(page.getByRole("button", { name: "New thread model: gpt-6.1-terra" })).toBeVisible();
  await hero.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "web-dashboard" }).click();
  await expect(hero.locator("[data-draft-project-trigger]")).toContainText("web-dashboard");
  await expect(page.getByRole("button", { name: "New thread model: gpt-6-luna" })).toBeVisible();
  // The person's own pick survives the host re-sending the same projects (a reconnect sends them again).
  await page.getByRole("button", { name: "New thread model: gpt-6-luna" }).click();
  await page.getByRole("dialog", { name: "Choose a model" }).getByRole("group", { name: "Codex", exact: true }).getByRole("button", { name: "GPT-6.1 Terra", exact: true }).click();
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
  await page.getByRole("dialog", { name: "Choose a model" }).getByRole("group", { name: "Codex", exact: true }).getByRole("button", { name: "GPT-6 Luna", exact: true }).click();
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
  await expect(hero.getByRole("heading")).toHaveText("What do you need done?");
  await page.getByLabel("Message", { exact: true }).fill("third");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() => received(page, "start_thread")).toHaveLength(3);
  expect((await received(page, "start_thread"))[2]!.cwd).toBeUndefined();
  expect((await received(page, "start_thread"))[2]!.projectId).toBeUndefined();
});
