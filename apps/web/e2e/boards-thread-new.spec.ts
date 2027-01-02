// Paper board checks for new thread (BranchToolbar, worktrees, refs), the row menu, fenced threads, answer
// rendering and sidebar paging (split from boards.spec.ts; shared helpers in testing/boards.ts).
import { expect, test } from "@playwright/test";
import { defaultFakeHostSettings, item } from "../src/host/fake-host/helpers.ts";
import { open, T0, fakeAppend, received, addChildCard } from "./testing/boards.ts";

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
  await expect(toolbar.getByRole("combobox", { name: "Branch: From current branch" })).toBeVisible();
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
  // Mark unread is live (enabled in the row menu's More submenu, owner 2026-12-11).
  await page.getByRole("menuitem", { name: "More", exact: true }).hover();
  await expect(page.getByRole("menuitem", { name: /Mark unread/ })).not.toHaveAttribute("aria-disabled", "true");
  await page.getByRole("menuitem", { name: "Mark done", exact: true }).click();
  await expect.poll(() => received(page, "settle_thread")).toEqual([expect.objectContaining({ threadId: "t-copy" })]);
  await row.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Reopen", exact: true }).click();
  await expect.poll(() => received(page, "unsettle_thread")).toEqual([expect.objectContaining({ threadId: "t-copy" })]);
  // The card is active again: the menu offers Mark done.
  await row.click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Mark done", exact: true })).toBeVisible();
  await page.getByRole("menuitem", { name: /^Archive/ }).click();
  await expect.poll(() => received(page, "archive_thread")).toEqual([expect.objectContaining({ threadId: "t-copy", archived: true })]);
  await expect(page.locator('[data-sidebar-row="goat2-local:t-copy"]')).toHaveCount(0);
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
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
  await expect(page.locator("[data-thread-fenced]")).toContainText("This thread could not save its log. GOAT is trying again.");
  await expect(page.getByLabel("Stop")).toHaveCount(0);
  await expect(page.locator('[data-timeline-row-kind="working"]')).toHaveCount(0);
  await expect(page.getByText("Also add a regression test for the sidebar key change")).toHaveCount(0);
  // The host takes nothing for it: a message stays in the composer with the notice, and nothing is sent.
  await page.getByLabel("Message", { exact: true }).fill("are you there?");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect(page.getByLabel("Message", { exact: true })).toHaveText("are you there?");
  await expect(page.getByRole("alert").filter({ hasText: "This thread could not save its log" })).not.toHaveCount(0);
  // Retry does nothing while fenced: the row stays "Not sent" with its Delete.
  await page.locator('[data-outbox="failed"]').getByRole("button", { name: "Retry" }).click();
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

test("a fenced bot thread takes nothing from bot home: the draft stays with the notice (lane C C5-3)", async ({ page }) => {
  await open(page, "2R-1");
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: unknown) => void } }).__goat2Fake;
    const card = { ...fake.world.threads["t-reviewer"]!.card, fenced: { at: new Date().toISOString(), reason: "log_write_failed" } };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
  });
  await expect(page.locator("[data-thread-fenced]")).toContainText("This thread could not save its log. GOAT is trying again.");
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
    fake.world.refs = { "/Users/you/api-server": { refs: [ref("main", false, true), ref("feature/billing", true, false)], hasPrimaryRemote: true } };
    const at = "2026-11-29T00:00:00Z";
    for (const subId of fake.projectSubs) fake.emit({ type: "projects", subId, projects: [{ id: "api-server", title: "api-server", workspaceRoot: "/Users/you/api-server", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }] });
  });
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  const toolbar = page.locator("[data-new-thread-toolbar]");
  await toolbar.locator("[data-composer-context-control]").filter({ hasText: "Local" }).first().click();
  await page.getByRole("menuitemradio", { name: "New worktree" }).click();
  // v1 prefers the default branch over the checked-out feature branch.
  const picker = toolbar.getByRole("combobox", { name: /^Branch:/ });
  await expect(picker).toHaveAccessibleName("Branch: From main (remote)");
  await picker.click();
  // v1's middle-truncated label splits the name for the accessibility tree ("feature/ billing").
  const featureRef = page.getByRole("option", { name: /^feature\/\s*billing current$/ });
  await expect(featureRef).toBeVisible();
  await featureRef.click();
  await expect(picker).toHaveAccessibleName("Branch: From feature/billing (remote)");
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
  const settings = (value: boolean | undefined) => {
    // An older host omits the field when value is undefined.
    const { newWorktreesStartFromOrigin: _origin, ...defaults } = defaultFakeHostSettings();
    return page.evaluate((settings) => {
      const fake = (window as unknown as { __goat2Fake: { settingsSubs: Set<string>; emit: (f: unknown) => void } }).__goat2Fake;
      for (const subId of fake.settingsSubs) fake.emit({ type: "settings", subId, settings });
    }, { ...defaults, ...(value === undefined ? {} : { newWorktreesStartFromOrigin: value }) });
  };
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

test("a refused message's row stays on one line in a narrow chat column: Retry, Copy to composer and Delete never wrap (P3-T S13 report)", async ({ page }) => {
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
  for (const name of ["Retry", "Copy to composer", "Delete"]) {
    const box = (await row.getByRole("button", { name, exact: true }).boundingBox())!;
    expect(box.height).toBeLessThan(20);
  }
  expect((await row.boundingBox())!.height).toBeLessThan(20);
});

test("an answer's single newlines render as line breaks in the thread view (owner 2026-11-30), and in the bot chat only in an Insight block (owner 2027-01-02)", async ({ page }) => {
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
  await expect(page.locator("[data-bot-timeline] .chat-markdown p", { hasText: "three" }).last().locator("br")).toHaveCount(0);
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

test("the rail's account avatar replaces the settings gear: its compact popover opens Settings, Keyboard shortcuts, switches Theme live, and opens About via the build row", async ({ page }) => {
  await open(page, "2R-1");
  const avatar = page.getByRole("button", { name: "Account and settings" });
  await expect(avatar).toBeVisible();
  await expect(page.getByRole("button", { name: "Settings", exact: true })).toHaveCount(0);
  await avatar.click();
  await expect(page.locator("[data-rail-account-name]")).toHaveText("This device");
  await expect(page.locator("[data-rail-account-subtitle]")).toHaveText("Demo · Connected");
  await expect(page.getByRole("menuitem", { name: "Settings", exact: true })).toBeVisible();
  const actions = ["Machines", "Account", "Settings", "Keyboard shortcuts", "About GOAT (Demo)"];
  await expect(page.getByRole("menuitem")).toHaveCount(actions.length);
  for (const name of actions) await expect(page.getByRole("menuitem", { name, exact: true })).toBeVisible();
  await expect(page.getByRole("menuitemradio")).toHaveCount(3);

  // Live theme switcher toggles html.dark without closing the popover.
  await page.getByRole("menuitemradio", { name: "Dark" }).click();
  await expect(page.locator("html")).toHaveClass(/\bdark\b/);
  await expect(page.getByRole("menu")).toBeVisible();
  await page.getByRole("menuitemradio", { name: "Light" }).click();
  await expect(page.locator("html")).not.toHaveClass(/\bdark\b/);
  await page.getByRole("menuitemradio", { name: "System" }).click();

  // Build row is clickable (not disabled) and opens Settings › About.
  const buildRow = page.locator("[data-rail-account-build]");
  await expect(buildRow).toContainText("Demo");
  await expect(buildRow).not.toHaveAttribute("aria-disabled", "true");
  await buildRow.click();
  await expect(page.locator('[data-settings-page="about"]')).toBeVisible();
  await expect(avatar).toHaveAttribute("aria-current", "page");

  // Keyboard: Enter opens the menu, arrows move, Escape closes it and focus goes back to the avatar; Enter on an item opens it.
  await avatar.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("menu")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  await expect(avatar).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("menu")).toBeVisible();
  // Keyboard opening focuses Machines; the next actions follow their visible order.
  await expect(page.getByRole("menuitem", { name: "Machines", exact: true })).toBeFocused();
  for (const name of ["Account", "Settings", "Keyboard shortcuts"]) {
    await page.keyboard.press("ArrowDown");
    await expect(page.getByRole("menuitem", { name, exact: true })).toBeFocused();
  }
  await page.keyboard.press("Enter");
  await expect(page.locator("[data-settings-nav]").getByRole("button", { name: "Shortcuts", exact: true })).toHaveAttribute("aria-current", "page");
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
      // discipline-allow: test-fixed-sleep moved from boards.spec.ts: simulates a slow host in the fake, no child process or deadline
      await new Promise((r) => setTimeout(r, 10));
    }
    // discipline-allow: test-fixed-sleep moved from boards.spec.ts: simulates a slow host in the fake, no child process or deadline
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
    // discipline-allow: test-fixed-sleep moved from boards.spec.ts: simulates a slow host in the fake, no child process or deadline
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
  // In the row menu's More submenu (owner 2026-12-11).
  await page.getByRole("menuitem", { name: "More", exact: true }).hover();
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
  await question.getByRole("button", { name: "Delete" }).click();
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
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete" }).click();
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
    type Frame = { type: string; subId?: string; machine?: { nodeId: string; name: string }; [key: string]: unknown };
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; received: Frame[]; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (f: Frame) => void } }).__goat2Fake;
    // A real relay tags a remote subscription's replies. The demo host serves local transcripts.
    const emit = fake.emit.bind(fake);
    fake.emit = (frame) => {
      const sub = frame.subId && fake.received.findLast((f) => f.type === "subscribe_thread" && f.subId === frame.subId);
      emit(sub && sub.machine ? { ...frame, machine: sub.machine } : frame);
    };
    const card = { ...fake.world.threads[id!]!.card, machine: { nodeId: "m2", name: "Studio" }, cardSeq: 5000 };
    for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
  }, threadId);
  // Local and relayed copies have distinct store keys. Select m2's row before resetting m2.
  const remoteRow = page.locator(`[data-sidebar-row="m2:${threadId}"]`);
  await remoteRow.click();
  await expect(remoteRow).toHaveAttribute("aria-current", "page");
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

test("sidebar sync status ignores remote machine replays, debounces short blips, and stays at bottom with 0px top shift", async ({ page }) => {
  await open(page, "1NEM-1");
  const header = page.locator("[data-thread-sidebar-header]");
  const list = page.locator("[data-thread-sidebar-list]");
  const footer = page.locator("[data-sidebar-sync-status]");
  const baselineTop = (await header.boundingBox())!.y;

  // Remote machine cards_reset must never flash the sidebar sync footer or shift Search.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; emit: (f: unknown) => void } }).__goat2Fake;
    for (const subId of fake.cardSubs) {
      fake.emit({ type: "cards_reset", subId, reason: "epoch_changed", epoch: "m2-b", machine: { nodeId: "m2", name: "Studio" } });
    }
  });
  await page.waitForTimeout(950);
  await expect(footer).toHaveCount(0);
  expect((await header.boundingBox())!.y).toBe(baselineTop);

  // A short local cards_reset -> cards_caught_up round-trip (< grace window) never flashes or shifts Search.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { epoch: string; threads: Record<string, { card: { cardSeq: number } }> }; emit: (f: unknown) => void } }).__goat2Fake;
    for (const subId of fake.cardSubs) {
      fake.emit({ type: "cards_reset", subId, reason: "epoch_changed", epoch: fake.world.epoch });
    }
    // discipline-allow: test-fixed-sleep moved from boards.spec.ts: simulates a slow host in the fake, no child process or deadline
    setTimeout(() => {
      for (const subId of fake.cardSubs) {
        let max = 0;
        for (const t of Object.values(fake.world.threads)) {
          max = Math.max(max, t.card.cardSeq);
          fake.emit({ type: "card_changed", subId, card: t.card });
        }
        fake.emit({ type: "cards_caught_up", subId, cursor: { epoch: fake.world.epoch, cardSeq: max } });
      }
    }, 150);
  });
  await page.waitForTimeout(950);
  await expect(footer).toHaveCount(0);
  expect((await header.boundingBox())!.y).toBe(baselineTop);

  // A sustained local cards_reset surfaces the quiet bottom footer without shifting Search.
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { epoch: string }; emit: (f: unknown) => void } }).__goat2Fake;
    for (const subId of fake.cardSubs) {
      fake.emit({ type: "cards_reset", subId, reason: "epoch_changed", epoch: fake.world.epoch });
    }
  });
  await expect(footer).toHaveAttribute("data-sidebar-sync-status", "updating");
  await expect(footer).toContainText("Updating");

  const headerAfter = (await header.boundingBox())!;
  const listAfter = (await list.boundingBox())!;
  const footerAfter = (await footer.boundingBox())!;
  expect(headerAfter.y).toBe(baselineTop);
  expect(footerAfter.y).toBeGreaterThanOrEqual(listAfter.y + listAfter.height - 1);
});
