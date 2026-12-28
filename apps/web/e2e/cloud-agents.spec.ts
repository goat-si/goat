import { expect, test, type Browser, type Page } from "@playwright/test";
import path from "node:path";
import { lowContrastText } from "./testing/contrast.ts";

// Cloud agents in the real page against the demo host's cloud preset (src/host/fakeCloudAgents.ts), which keeps every request it
// answered. GOAT2_SHOT_DIR keeps the screenshots.
const shotDir = process.env.GOAT2_SHOT_DIR;
const PARTS = "[data-cloud-panel],[data-cloud-sessions],[data-cloud-session-dialog],[data-cloud-handoff],[data-new-thread-toolbar]";

interface Seen { readonly type: string; readonly request?: { readonly kind: string; readonly id?: string; readonly refresh?: boolean; readonly control?: { readonly kind: string; readonly allowWake?: boolean }; readonly input?: Record<string, unknown> }; readonly action?: string; readonly filePaths?: string[]; readonly branchName?: string; readonly branch?: string }
interface Scene { seen: Seen[]; access: Record<string, unknown>; named: Record<string, unknown[]>; refusals: Record<string, unknown>; branch: string | null; files: unknown[]; folders: Record<string, unknown[]>; unpushed: number; head: number; hold: string | null; providers: Array<{ providerId: string; accounts: Array<{ providerInstanceId: string; health?: unknown }> }> }

const seen = (page: Page) => page.evaluate(() => (window as unknown as { __goat2FakeHost: { cloudAgents: Scene } }).__goat2FakeHost.cloudAgents.seen);
const patch = (page: Page, change: Partial<Scene>) =>
  page.evaluate((next) => { Object.assign((window as unknown as { __goat2FakeHost: { cloudAgents: Scene } }).__goat2FakeHost.cloudAgents, next); }, change);
const kinds = (frames: ReadonlyArray<Seen>) => frames.map((frame) => frame.request?.kind ?? frame.action ?? frame.type);

async function open(browser: Browser, scheme: "light" | "dark") {
  const context = await browser.newContext({ locale: "en-US", colorScheme: scheme, viewport: { width: 1280, height: 860 }, deviceScaleFactor: 2 });
  const page = await context.newPage();
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto("/?fake=machine-picker&demo=cloud");
  await page.waitForFunction(() => Boolean((window as unknown as { __goat2Fake?: unknown }).__goat2Fake));
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click();
  await expect(page.locator("[data-cloud-control]")).toHaveText("Cloud");
  return { page, done: async () => { expect(errors).toEqual([]); await context.close(); } };
}

async function pick(page: Page, account: string) {
  await page.locator("[data-cloud-control]").click();
  await page.locator('[data-cloud-account="' + account + '"]').click();
}

for (const scheme of ["light", "dark"] as const) {
  const shoot = async (page: Page, name: string) => {
    await page.mouse.move(0, 0);
    if (shotDir) await page.screenshot({ path: path.join(shotDir, name + "-" + scheme + ".png"), animations: "disabled" });
    expect(await lowContrastText(page, PARTS, "[data-cloud-panel-body], [data-cloud-session-dialog], [data-cloud-handoff]"), name).toEqual([]);
  };

  test("composer panel and gate " + scheme, async ({ browser }) => {
    const { page, done } = await open(browser, scheme);
    await patch(page, { files: [] });
    // Nothing was asked of a provider yet: the draft is off the cloud.
    expect(kinds(await seen(page)).filter((kind) => kind === "preflight" || kind === "spawn")).toEqual([]);
    await pick(page, "devin-work");
    await expect(page.locator('[data-cloud-gate="start"]')).toContainText("github.com/goat-si/goat · main · private");
    await expect(page.locator('[data-cloud-account="devin-old"]')).toContainText("Paused in Settings.");
    await expect(page.locator('[data-cloud-connect="codexCloud"]')).toContainText("Connect Codex");
    await expect(page.locator('[data-cloud-account="antigravity-2"]')).toContainText("Add API key");
    await page.locator('[data-cloud-option="model"]').click();
    await page.getByRole("option", { name: "SWE-2", exact: true }).click();
    await page.locator('[data-cloud-option="machine"]').click();
    await expect(page.getByRole("option", { name: /GPU/ })).toContainText("8 vCPU · 64 GB · 400 GB disk · A10G");
    await page.getByRole("option", { name: /GPU/ }).click();
    await page.locator('input[data-cloud-option="limit"]').fill("5");
    await shoot(page, "1-composer-panel");

    await patch(page, { access: { "devin-work": { access: "reauth_or_install_needed", actionUrl: "https://github.com/apps/devin" } } });
    await page.locator('[data-cloud-account="antigravity"]').click();
    await expect(page.locator('[data-cloud-advisory="antigravity"]')).toBeVisible();
    await page.locator('[data-cloud-account="devin-work"]').click();
    await expect(page.locator('[data-cloud-gate="blocked"]')).toContainText("Devin has no access to this repository");
    await page.locator("[data-cloud-panel-body]").evaluate((el) => { el.scrollTop = el.scrollHeight; });
    await shoot(page, "2-gate-blocked");
    // One press moves to the account that reaches it.
    await page.locator('[data-cloud-switch="devin-personal"]').click();
    await expect(page.locator('[data-cloud-gate="start"]')).toBeVisible();
    await expect(page.locator("[data-cloud-control]")).toContainText("Devin · Personal");
    await done();
  });

  test("models and effort of the account " + scheme, async ({ browser }) => {
    const { page, done } = await open(browser, scheme);
    await patch(page, { files: [], named: { "devin-work": [{ id: "swe-3-low", label: "SWE-3", efforts: ["Low", "High", "Max"] }, { id: "devin-auto", label: "Fusion", efforts: [] }] } });
    await pick(page, "devin-work");
    await expect(page.locator('[data-cloud-gate="start"]')).toBeVisible();
    const [model, effort] = [page.locator('[data-cloud-option="model"]'), page.locator('[data-cloud-option="effort"]')];
    // The check just told what this account may use. Without a model there is no effort to choose.
    await expect(effort).toHaveText("Choose a model first");
    await expect(effort).toBeDisabled();
    await model.click();
    await expect(page.getByRole("option")).toHaveText(["Default", "SWE-3", "Fusion"]);
    await page.getByRole("option", { name: "SWE-3", exact: true }).click();
    await effort.click();
    await expect(page.getByRole("option")).toHaveText(["Default", "Low", "High", "Max"]);
    await page.getByRole("option", { name: "Max", exact: true }).click();
    await expect(page.locator("[data-cloud-phrase]")).toHaveText("SWE-3 · Max");
    await effort.scrollIntoViewIfNeeded();
    await shoot(page, "10-model-effort");
    // Another model does not keep the effort.
    await model.click();
    await page.getByRole("option", { name: "Fusion", exact: true }).click();
    await expect(page.locator("[data-cloud-phrase]")).toHaveText("Fusion");
    await expect(effort).toBeDisabled();
    await model.click();
    await page.getByRole("option", { name: "SWE-3", exact: true }).click();
    await effort.click();
    await page.getByRole("option", { name: "High", exact: true }).click();
    await page.keyboard.press("Escape");
    await page.getByLabel("Message", { exact: true }).fill("Tidy the readme");
    await page.keyboard.press("Enter");
    await expect(page.locator('[data-cloud-session="s-new-1"]')).toBeVisible();
    const spawn = (await seen(page)).find((frame) => frame.request?.kind === "spawn");
    expect(spawn?.request?.input).toMatchObject({ providerInstanceId: "devin-work", model: "swe-3-low", effort: "High" });
    await done();
  });

  test("a model the account lost stops the start " + scheme, async ({ browser }) => {
    const { page, done } = await open(browser, scheme);
    await patch(page, { files: [] });
    await pick(page, "devin-work");
    await expect(page.locator('[data-cloud-gate="start"]')).toBeVisible();
    await page.locator('[data-cloud-option="model"]').click();
    await page.getByRole("option", { name: "SWE-2", exact: true }).click();
    await page.keyboard.press("Escape");
    await page.evaluate(() => {
      const scene = (window as unknown as { __goat2FakeHost: { cloudAgents: { named: Record<string, unknown[]>; learn(account: string): void } } }).__goat2FakeHost.cloudAgents;
      scene.named = { "devin-work": [{ id: "devin-auto", label: "Fusion", efforts: [] }] };
      scene.learn("devin-work");
    });
    await page.getByLabel("Message", { exact: true }).fill("Tidy the readme");
    await page.keyboard.press("Enter");
    // Nothing starts on a model nobody chose. The composer says so, names what is left and keeps the text. Nothing covers the message.
    const message = page.getByText("Devin no longer offers this account the model or effort you chose");
    await expect(message).toBeVisible();
    await expect(page.locator("[data-cloud-panel]")).toHaveCount(0);
    expect(await message.evaluate((el) => { const box = el.getBoundingClientRect(); return el.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2)); })).toBe(true);
    await expect(page.locator("[data-cloud-phrase]")).toHaveText("Devin's default model");
    await expect(page.getByLabel("Message", { exact: true })).toHaveText("Tidy the readme");
    expect(kinds(await seen(page))).not.toContain("spawn");
    await shoot(page, "11-choice-gone");
    await done();
  });

  test("lifecycle " + scheme, async ({ browser }) => {
    const { page, done } = await open(browser, scheme);
    const section = page.locator("[data-cloud-sessions]");
    await expect(section.locator("[data-cloud-session]")).toHaveCount(5);
    await expect(section.locator("[data-cloud-session]").first()).toContainText("Waiting for you");
    await section.locator('[data-cloud-session="s-sleep"]').click();
    const dialog = page.locator("[data-cloud-session-dialog]");
    await expect(dialog).toContainText("Sleeping");
    await expect(dialog.locator('[data-cloud-step="wake"]')).toBeVisible();
    await shoot(page, "3-session-sleeping");
    await page.keyboard.press("Escape");
    await section.locator('[data-cloud-session="s-pr"]').click();
    await expect(dialog).toContainText("github.com/goat-si/goat/pull/7300");
    await page.keyboard.press("Escape");
    // Looking at them asked no provider about them and sent no step.
    const looked = (await seen(page)).filter((frame) => frame.request?.kind === "control" || (frame.request?.refresh && frame.request.id !== "s-run"));
    expect(looked).toEqual([]);

    await section.locator('[data-cloud-session="s-run"]').click();
    await expect(dialog).toContainText("$1.20 of $5.00");
    await shoot(page, "4-session-running");
    await dialog.locator('[data-cloud-step="keepAwake"]').click();
    await dialog.locator('[data-cloud-step="cancelKeepAwake"]').click();
    await dialog.locator('[data-cloud-step="sleep"]').click();
    await dialog.locator("[data-cloud-message]").fill("Go on");
    await dialog.locator('[data-cloud-step="wakeAndSend"]').click();
    await expect(dialog.locator('[data-cloud-step="sleep"]')).toBeVisible();
    await page.keyboard.press("Escape");

    await section.locator('[data-cloud-session="s-limit"]').click();
    const raise = dialog.locator('[data-cloud-step="raiseBudgetAndResume"]');
    await dialog.locator("[data-cloud-raise] input").fill("5");
    await expect(raise).toBeDisabled();
    await dialog.locator("[data-cloud-raise] input").fill("8");
    await shoot(page, "5-session-limit");
    await raise.click();
    await expect(dialog).toContainText("Working");
    const controls = (await seen(page)).flatMap((frame) => (frame.request?.kind === "control" ? [frame.request.control] : []));
    expect(controls).toEqual([{ kind: "keepAwake" }, { kind: "cancelKeepAwake" }, { kind: "sleep" }, { kind: "send", text: "Go on", allowWake: true }, { kind: "raiseBudgetAndResume", maxCostCents: 800 }]);
    await done();
  });

  test("a Grok sign-in without a key " + scheme, async ({ browser }) => {
    const { page, done } = await open(browser, scheme);
    await page.locator("[data-cloud-control]").click();
    // An account without either way says both, and leads to its settings.
    const none = page.locator('[data-cloud-account="grok-none"]');
    await expect(none).toContainText("Needs a Grok Build sign-in");
    await expect(none).toContainText("CURSOR_API_KEY");
    await expect(none.locator("[data-cloud-account-manage]")).toHaveText("Manage");
    await page.locator('[data-cloud-account="grok-build"]').click();
    await expect(page.locator('[data-cloud-gate="start"]')).toBeVisible();
    await page.locator('[data-cloud-account="grok-none"]').scrollIntoViewIfNeeded();
    await shoot(page, "8-grok-sign-in");
    await page.keyboard.press("Escape");

    // Its session can be read, and offers no message and no stop.
    const section = page.locator("[data-cloud-sessions]");
    await section.getByRole("button", { name: /^Show \d+ more$/ }).click();
    await section.locator('[data-cloud-session="s-grok-build"]').click();
    const dialog = page.locator("[data-cloud-session-dialog]");
    await expect(dialog).toContainText("docs/import.md");
    await expect(dialog).toContainText("Open in Grok");
    await expect(dialog.locator("[data-cloud-step]")).toHaveCount(0);
    await expect(dialog.locator("[data-cloud-message]")).toHaveCount(0);
    await shoot(page, "9-grok-session");
    await done();
  });

  test("handoff " + scheme, async ({ browser }) => {
    const { page, done } = await open(browser, scheme);
    await pick(page, "devin-work");
    await expect(page.locator('[data-cloud-gate="start"]')).toBeVisible();
    await page.keyboard.press("Escape");
    await page.getByLabel("Message", { exact: true }).fill("Speed up the search");
    await page.keyboard.press("Enter");
    const dialog = page.locator("[data-cloud-handoff]");
    await expect(dialog.locator("[data-cloud-handoff-file]")).toHaveCount(6);
    // The secret inside the new folder is named, first and not selected.
    await expect(dialog.locator('[data-cloud-handoff-file="services/api/.env"]')).toContainText("Looks like a secret");
    await expect(dialog.locator('[data-cloud-handoff-file="services/api/.env"]').getByRole("checkbox")).not.toBeChecked();
    await expect(dialog.locator("[data-cloud-handoff-count]")).toHaveText("4 of 6 files");
    await shoot(page, "6-handoff");
    const push = dialog.locator("[data-cloud-handoff-push]");
    await dialog.locator('[data-cloud-handoff-file=".env.local"]').getByRole("checkbox").click();
    await expect(push).toBeDisabled();
    await expect(dialog.locator('[data-cloud-handoff-confirm="secrets"]')).toBeVisible();
    await shoot(page, "7-handoff-secret");
    await dialog.locator('[data-cloud-handoff-file=".env.local"]').getByRole("checkbox").click();
    expect(kinds(await seen(page)).filter((kind) => ["commit_push", "push", "git_create_branch", "spawn"].includes(kind))).toEqual([]);

    // A hook refuses the push after the branch was made: nothing starts, and trying again goes on from there.
    await patch(page, { refusals: { after_commit: { code: "failed_precondition", reason: "git_failed", message: "The pre-push hook refused this push.", retryable: false } } });
    await push.click();
    await expect(dialog.locator('[data-cloud-handoff-trouble="retry"]')).toContainText("pre-push hook");
    expect(kinds(await seen(page))).not.toContain("spawn");
    await push.click();
    await expect(page.locator('[data-cloud-handoff="done"]')).toContainText("Started in Devin");
    await shoot(page, "8-handoff-done");
    const frames = await seen(page);
    const steps = frames.filter((frame) => frame.action || frame.request?.kind === "spawn");
    expect(kinds(steps)).toEqual(["commit_push", "push", "spawn"]);
    expect(steps[0]?.filePaths).toEqual(["apps/web/src/search/index.ts", "apps/web/src/search/rank.ts", "services/api/routes/health.ts", "services/api/server.ts"]);
    expect(steps[0]?.branchName).toMatch(/^goat-handoff\/speed-up-the-search-[0-9a-f]{8}$/);
    expect(steps[2]?.request?.input).toMatchObject({ providerId: "devinCloud", providerInstanceId: "devin-work", prompt: "Speed up the search", repos: [{ branch: steps[0]?.branchName }] });
    await page.getByRole("button", { name: "Switch back to main" }).click();
    await expect(page.locator("[data-cloud-switch-back]")).toHaveCount(0);
    expect((await seen(page)).filter((frame) => frame.type === "git_checkout_branch").map((frame) => frame.branch)).toEqual([steps[0]?.branchName, "main"]);
    await page.getByRole("button", { name: "Close", exact: true }).last().click();
    // The draft is empty and off the cloud again, and the session is in the list.
    await expect(page.locator("[data-cloud-control]")).toHaveText("Cloud");
    await expect(page.getByLabel("Message", { exact: true })).toHaveText("");
    await expect(page.locator('[data-cloud-session="s-new-1"]')).toBeVisible();
    await done();
  });
}

test("a clean project starts at once, and a blocked account opens the panel with the draft kept", async ({ browser }) => {
  const { page, done } = await open(browser, "light");
  await patch(page, { files: [], access: { "devin-work": { access: "sso_authorization_required" } } });
  await pick(page, "devin-work");
  await expect(page.locator('[data-cloud-gate="blocked"]')).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator("[data-cloud-panel]")).toHaveCount(0);
  await page.getByLabel("Message", { exact: true }).fill("Tidy the readme");
  await page.keyboard.press("Enter");
  await expect(page.locator("[data-cloud-panel]")).toBeVisible();
  await expect(page.getByLabel("Message", { exact: true })).toHaveText("Tidy the readme");
  expect(kinds(await seen(page))).not.toContain("spawn");
  await patch(page, { access: {} });
  await page.locator('[data-cloud-gate-action="check_again"]').click();
  await expect(page.locator('[data-cloud-gate="start"]')).toBeVisible();
  await page.keyboard.press("Escape");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect(page.locator('[data-cloud-session="s-new-1"]')).toBeVisible();
  expect(kinds(await seen(page)).filter((kind) => kind === "spawn")).toHaveLength(1);
  await done();
});

async function openHandoff(page: Page, text: string) {
  await pick(page, "devin-work");
  await expect(page.locator('[data-cloud-gate="start"]')).toBeVisible();
  await page.keyboard.press("Escape");
  await page.getByLabel("Message", { exact: true }).fill(text);
  await page.keyboard.press("Enter");
  const dialog = page.locator("[data-cloud-handoff]");
  await expect(dialog.locator("[data-cloud-handoff-files]")).toBeVisible();
  return dialog;
}
const writes = async (page: Page) => kinds(await seen(page)).filter((kind) => ["commit_push", "push", "git_create_branch", "spawn"].includes(kind));

test("a file that became a folder is never offered, and a folder that changed after the look is looked at again", async ({ browser }) => {
  const { page, done } = await open(browser, "light");
  await patch(page, { files: [{ path: "config", insertions: 0, deletions: 3 }, { path: "a.ts", insertions: 1, deletions: 0 }], folders: { "": [{ path: "config", kind: "directory" }, { path: "a.ts", kind: "file" }] } });
  const dialog = await openHandoff(page, "Tidy up");
  const config = dialog.locator('[data-cloud-handoff-file="config"]');
  await expect(config).toContainText("May be a folder now");
  await expect(config.getByRole("checkbox")).toBeDisabled();
  // Someone commits in the folder while the dialog is open.
  await patch(page, { unpushed: 1 });
  await dialog.locator("[data-cloud-handoff-push]").click();
  await expect(dialog.locator("[data-cloud-handoff-trouble]")).toContainText("The folder changed since you looked");
  await expect(dialog.locator('[data-cloud-handoff-confirm="commits"]')).toContainText("(1)");
  await expect(dialog.locator("[data-cloud-handoff-push]")).toBeDisabled();
  expect(await writes(page)).toEqual([]);
  await dialog.locator('[data-cloud-handoff-confirm="commits"]').getByRole("checkbox").click();
  await dialog.locator("[data-cloud-handoff-push]").click();
  await expect(page.locator('[data-cloud-handoff="done"]')).toBeVisible();
  const commit = (await seen(page)).find((frame) => frame.action === "commit_push");
  expect(commit?.filePaths).toEqual(["a.ts"]);
  await done();
});

test("a push that failed says that the files are on this machine only, and going back keeps the task", async ({ browser }) => {
  const { page, done } = await open(browser, "dark");
  const dialog = await openHandoff(page, "Speed up the search");
  await patch(page, { refusals: { after_commit: { code: "failed_precondition", reason: "git_failed", message: "The pre-push hook refused this push.", retryable: false } } });
  await dialog.locator("[data-cloud-handoff-push]").click();
  await expect(dialog.locator("[data-cloud-switch-back]")).toContainText("on this machine only");
  await dialog.getByRole("button", { name: "Switch back to main" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByLabel("Message", { exact: true })).toHaveText("Speed up the search");
  expect((await seen(page)).filter((frame) => frame.type === "git_checkout_branch")).toMatchObject([{ branch: "main" }]);
  expect(await writes(page)).not.toContain("spawn");
  await done();
});

test("a commit made by hand after a refused step is shown and confirmed before anything is pushed", async ({ browser }) => {
  const { page, done } = await open(browser, "light");
  const dialog = await openHandoff(page, "Speed up the search");
  const push = dialog.locator("[data-cloud-handoff-push]");
  await patch(page, { refusals: { after_commit: { code: "failed_precondition", reason: "git_failed", message: "The pre-push hook refused this push.", retryable: false } } });
  await push.click();
  await expect(dialog.locator("[data-cloud-handoff-trouble]")).toContainText("pre-push hook");
  // The two secrets that were left out are committed in a terminal.
  await patch(page, { files: [], unpushed: 1, head: 9 });
  await push.click();
  await expect(dialog.locator("[data-cloud-handoff-trouble]")).toContainText("The folder changed since you looked");
  await expect(dialog.locator('[data-cloud-handoff-confirm="commits"]')).toBeVisible();
  await expect(push).toBeDisabled();
  expect(await writes(page)).toEqual(["commit_push"]);
  await done();
});

const refusal = (message: string) => ({ code: "failed_precondition", reason: "git_failed", message, retryable: false });

test("a file unticked after a step that never began is not pushed", async ({ browser }) => {
  const { page, done } = await open(browser, "light");
  await patch(page, { files: [{ path: "a.ts", insertions: 1, deletions: 0 }, { path: "customer-notes.txt", insertions: 4, deletions: 0 }] });
  const dialog = await openHandoff(page, "Tidy up");
  await patch(page, { refusals: { commit_push: refusal("Cannot push because no git remote is configured for this repository.") } });
  await dialog.locator("[data-cloud-handoff-push]").click();
  await expect(dialog.locator("[data-cloud-handoff-trouble]")).toContainText("no git remote");
  await dialog.locator('[data-cloud-handoff-file="customer-notes.txt"]').getByRole("checkbox").click();
  await expect(dialog.locator("[data-cloud-handoff-count]")).toHaveText("1 of 2 files");
  await dialog.locator("[data-cloud-handoff-push]").click();
  await expect(page.locator('[data-cloud-handoff="done"]')).toBeVisible();
  expect((await seen(page)).filter((frame) => frame.action === "commit_push").at(-1)?.filePaths).toEqual(["a.ts"]);
  await done();
});

test("an unticked file stays unticked when the list is read again, until a person ticks it", async ({ browser }) => {
  const { page, done } = await open(browser, "light");
  const notes = { path: "customer-notes.txt", insertions: 4, deletions: 0 };
  await patch(page, { files: [{ path: "a.ts", insertions: 1, deletions: 0 }, notes] });
  const dialog = await openHandoff(page, "Tidy up");
  const push = dialog.locator("[data-cloud-handoff-push]");
  const box = (file: string) => dialog.locator('[data-cloud-handoff-file="' + file + '"]').getByRole("checkbox");
  const confirm = dialog.locator('[data-cloud-handoff-confirm="commits"]').getByRole("checkbox");
  const sent = async () => (await seen(page)).filter((frame) => frame.action === "commit_push").map((frame) => frame.filePaths);
  await box("customer-notes.txt").click();
  await patch(page, { refusals: { after_branch: refusal("The pre-commit hook refused this commit.") } });
  await push.click();
  await expect(dialog.locator("[data-cloud-handoff-trouble]")).toContainText("pre-commit hook");
  await expect(confirm).toBeVisible();
  await expect(box("a.ts")).toBeChecked();
  await expect(box("customer-notes.txt")).not.toBeChecked();
  await expect(dialog.locator("[data-cloud-handoff-count]")).toHaveText("1 of 2 files");

  // The folder changes before the next try. A new file is proposed as usual, and the unticked one is still left out.
  await patch(page, { files: [{ path: "a.ts", insertions: 1, deletions: 0 }, { path: "b.ts", insertions: 2, deletions: 0 }, notes], unpushed: 1 });
  await confirm.click();
  await push.click();
  await expect(dialog.locator("[data-cloud-handoff-trouble]")).toContainText("The folder changed since you looked");
  await expect(box("b.ts")).toBeChecked();
  await expect(box("customer-notes.txt")).not.toBeChecked();
  expect(await sent()).toEqual([["a.ts"]]);

  // Ticked on purpose, it is chosen like any other file, also after one more refused commit.
  await box("customer-notes.txt").click();
  await box("b.ts").click();
  await confirm.click();
  await patch(page, { refusals: { after_branch: refusal("The pre-commit hook refused this commit.") } });
  await push.click();
  await expect(dialog.locator("[data-cloud-handoff-trouble]")).toContainText("pre-commit hook");
  await expect(box("customer-notes.txt")).toBeChecked();
  await expect(box("b.ts")).not.toBeChecked();
  await confirm.click();
  await push.click();
  await expect(page.locator('[data-cloud-handoff="done"]')).toBeVisible();
  expect((await sent()).at(-1)).toEqual(["a.ts", "customer-notes.txt"]);
  await done();
});

test("a file left out before a refused commit is not pushed by the next try", async ({ browser }) => {
  const { page, done } = await open(browser, "light");
  await patch(page, { files: [{ path: "a.ts", insertions: 1, deletions: 0 }, { path: "customer-notes.txt", insertions: 4, deletions: 0 }] });
  const dialog = await openHandoff(page, "Tidy up");
  await dialog.locator('[data-cloud-handoff-file="customer-notes.txt"]').getByRole("checkbox").click();
  await patch(page, { refusals: { after_branch: refusal("The pre-commit hook refused this commit.") } });
  await dialog.locator("[data-cloud-handoff-push]").click();
  await dialog.locator('[data-cloud-handoff-confirm="commits"]').getByRole("checkbox").click();
  await dialog.locator("[data-cloud-handoff-push]").click();
  await expect(page.locator('[data-cloud-handoff="done"]')).toBeVisible();
  expect((await seen(page)).filter((frame) => frame.action === "commit_push").map((frame) => frame.filePaths)).toEqual([["a.ts"], ["a.ts"]]);
  await done();
});

test("switching back and trying again never run together", async ({ browser }) => {
  const { page, done } = await open(browser, "light");
  await patch(page, { files: [{ path: "a.ts", insertions: 1, deletions: 0 }] });
  const dialog = await openHandoff(page, "Tidy up");
  const push = dialog.locator("[data-cloud-handoff-push]");
  await patch(page, { refusals: { after_branch: refusal("The pre-commit hook refused this commit.") } });
  await push.click();
  await expect(dialog.locator("[data-cloud-handoff-trouble]")).toContainText("pre-commit hook");
  // A fresh look asks about commits again. With that answered, only the switch keeps the button off.
  const confirm = dialog.locator('[data-cloud-handoff-confirm="commits"]').getByRole("checkbox");
  await confirm.click();
  await expect(push).toBeEnabled();
  // The host has switched the folder to main, and its answer is still on the way.
  await patch(page, { hold: "git_checkout_branch" });
  await dialog.getByRole("button", { name: "Switch back to main" }).click();
  await expect.poll(async () => (await seen(page)).filter((frame) => frame.type === "git_checkout_branch").length).toBe(1);
  await expect(push).toBeDisabled();
  await push.dispatchEvent("click");
  expect(await writes(page)).toEqual(["commit_push"]);
  await page.evaluate(() => { (window as unknown as { __goat2FakeHost: { cloudAgents: { release(): void } } }).__goat2FakeHost.cloudAgents.release(); });
  await expect(dialog).toHaveCount(0);
  expect(await writes(page)).toEqual(["commit_push"]);
  await done();
});

test("a handoff pushes nothing for a model that is gone, and names the model it starts with", async ({ browser }) => {
  const { page, done } = await open(browser, "light");
  await pick(page, "devin-work");
  await expect(page.locator('[data-cloud-gate="start"]')).toBeVisible();
  await page.locator('[data-cloud-option="model"]').click();
  await page.getByRole("option", { name: "SWE-2", exact: true }).click();
  await page.keyboard.press("Escape");
  await page.getByLabel("Message", { exact: true }).fill("Tidy up");
  // The check of this Send tells other models than the ones the person chose from.
  await patch(page, { named: { "devin-work": [{ id: "devin-auto", label: "Fusion", efforts: [] }] } });
  await page.keyboard.press("Enter");
  const dialog = page.locator("[data-cloud-handoff]");
  const push = dialog.locator("[data-cloud-handoff-push]");
  await expect(push).toBeEnabled();
  // Another account never had the choice, and the dialog says what it would run.
  await dialog.locator("[data-cloud-handoff-account]").click();
  await page.getByRole("option", { name: "Devin · Personal" }).click();
  await expect(dialog.locator("[data-cloud-handoff-model]")).toHaveText("Devin's default model");
  await dialog.locator("[data-cloud-handoff-account]").click();
  await page.getByRole("option", { name: "Devin · Work" }).click();
  await push.click();
  await expect(dialog.locator("[data-cloud-handoff-trouble]")).toContainText("Devin no longer offers this account the model");
  expect(await writes(page)).toEqual([]);
  await expect(dialog.locator("[data-cloud-handoff-model]")).toHaveText("Devin's default model");
  await push.click();
  await expect(page.locator('[data-cloud-handoff="done"]')).toBeVisible();
  expect(await writes(page)).toEqual(["commit_push", "spawn"]);
  const spawn = (await seen(page)).find((frame) => frame.request?.kind === "spawn");
  expect(spawn?.request?.input).not.toHaveProperty("model");
  await done();
});

test("a limit the account cannot keep stops the start", async ({ browser }) => {
  const { page, done } = await open(browser, "light");
  await pick(page, "devin-work");
  await page.locator('input[data-cloud-option="limit"]').fill("5");
  await page.keyboard.press("Escape");
  await page.getByLabel("Message", { exact: true }).fill("Tidy up");
  await page.keyboard.press("Enter");
  const dialog = page.locator("[data-cloud-handoff]");
  await expect(dialog.locator("[data-cloud-handoff-limit]")).toHaveText("5");
  await dialog.locator("[data-cloud-handoff-account]").click();
  await page.getByRole("option", { name: "Grok · xAI" }).click();
  await expect(dialog.locator("[data-cloud-limit-lost]")).toContainText("Grok cannot keep the spending limit");
  await expect(dialog.locator("[data-cloud-handoff-push]")).toBeDisabled();
  expect(await writes(page)).toEqual([]);
  await done();
});

test("a thread's handoff does not propose an account that reached its limit since the accounts were read", async ({ browser }) => {
  const { page, done } = await open(browser, "light");
  await page.evaluate(() => {
    const scene = (window as unknown as { __goat2FakeHost: { cloudAgents: Scene } }).__goat2FakeHost.cloudAgents;
    for (const provider of scene.providers) for (const account of provider.accounts) if (account.providerInstanceId === "devin-work") account.health = { status: "cooldown" };
  });
  await page.getByRole("button", { name: /^Fix flaky auth redirect/ }).first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "Move", exact: true }).hover();
  await page.getByRole("menuitem", { name: /Continue in the cloud/ }).click();
  const dialog = page.locator("[data-cloud-handoff]");
  await expect(dialog.locator("[data-cloud-handoff-account]")).toContainText("No account can take work");
  await expect(dialog.locator("[data-cloud-handoff-push]")).toBeDisabled();
  await done();
});

test("a host without cloud agents shows none of it", async ({ page }) => {
  await page.goto("/?fake=machine-picker");
  await page.waitForFunction(() => Boolean((window as unknown as { __goat2Fake?: unknown }).__goat2Fake));
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click();
  await expect(page.locator("[data-new-thread-toolbar]").getByLabel("Run on")).toBeVisible();
  await expect(page.locator("[data-cloud-control], [data-cloud-sessions]")).toHaveCount(0);
});
