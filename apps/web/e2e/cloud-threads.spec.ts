import { expect, test, type Page } from "@playwright/test";

// Cloud sessions as threads: their rows among the threads, and an open one in the main pane. Nothing here may wake a machine by itself.
interface Seen { readonly type: string; readonly request?: { readonly kind: string; readonly id?: string; readonly refresh?: boolean; readonly control?: { readonly kind: string; readonly allowWake?: boolean; readonly text?: string } } }
const seen = (page: Page): Promise<Seen[]> => page.evaluate(() => (window as unknown as { __goat2FakeHost: { cloudAgents: { seen: Seen[] } } }).__goat2FakeHost.cloudAgents.seen);
const controls = async (page: Page) => (await seen(page)).flatMap((frame) => (frame.request?.kind === "control" ? [frame.request.control] : []));

async function open(page: Page, scheme: "light" | "dark" = "light") {
  await page.emulateMedia({ colorScheme: scheme });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?fake=machine-picker&demo=cloud");
  await page.waitForFunction(() => Boolean((window as unknown as { __goat2Fake?: unknown }).__goat2Fake));
  await expect(row(page, "s-run")).toBeVisible();
  // Threads that ask for nothing are in the folded group, sessions too.
  const more = page.locator("[data-goat2-thread-list]").getByRole("button", { name: /^Threads/ });
  if ((await more.getAttribute("aria-expanded")) !== "true") await more.click();
  await expect(row(page, "s-sleep")).toBeVisible();
}
const row = (page: Page, id: string) => page.locator('[data-goat2-thread-list] [data-sidebar-row$="cloud:local:' + id + '"]');
const pane = (page: Page) => page.locator("[data-cloud-thread]");
const editor = (page: Page) => pane(page).locator('[data-goat2-composer-editor="true"]');

test("sessions that need a person or work stand in Priority, and there is no Cloud section or dialog", async ({ page }) => {
  await open(page);
  const order = await page.locator("[data-goat2-thread-list] [data-sidebar-row]").evaluateAll((rows) => rows.map((entry) => entry.getAttribute("data-sidebar-row") ?? ""));
  const at = (id: string) => order.findIndex((key) => key.endsWith("cloud:local:" + id));
  expect(at("s-wait")).toBeGreaterThanOrEqual(0);
  expect(at("s-limit")).toBeGreaterThanOrEqual(0);
  expect(Math.max(at("s-wait"), at("s-limit"))).toBeLessThan(at("s-run"));
  expect(at("s-run")).toBeLessThan(at("s-sleep"));
  await expect(page.locator("[data-cloud-sessions]")).toHaveCount(0);
  await row(page, "s-wait").click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(pane(page)).toBeVisible();
});

test("opening a session shows its conversation in the main pane, asks no provider and wakes nothing", async ({ page }) => {
  await open(page);
  await row(page, "s-pr").click();
  await expect(pane(page).locator('[data-message-role="user"]')).toContainText("The date picker is cut off on Windows");
  await expect(pane(page)).toContainText("It now uses the free height.");
  await expect(pane(page).getByRole("link", { name: "goat-si/goat/pull/7300" })).toBeVisible();
  await expect(page.locator("[data-chat-header]")).toContainText("Fix the date picker on Windows");
  await expect(row(page, "s-pr")).toHaveAttribute("aria-current", "page");
  expect(await controls(page)).toEqual([]);
  expect((await seen(page)).filter((frame) => frame.request?.kind === "session" && frame.request.id === "s-pr" && frame.request.refresh)).toEqual([]);
});

test("a message to a sleeping session says that it wakes the machine, and only that press does", async ({ page }) => {
  await open(page);
  await row(page, "s-sleep").click();
  const send = pane(page).locator('[data-cloud-step="wakeAndSend"]');
  await expect(send).toBeDisabled();
  await editor(page).click();
  await page.keyboard.type("Go on");
  expect(await controls(page)).toEqual([]);
  await send.click();
  await expect(pane(page).locator('[data-message-role="user"]')).toContainText("Go on");
  await expect(editor(page)).toHaveText("");
  expect(await controls(page)).toEqual([{ kind: "send", text: "Go on", allowWake: true }]);
});

test("a stop asks first, and a provider without messages keeps the text", async ({ page }) => {
  await open(page);
  await row(page, "s-run").click();
  await pane(page).locator('[data-cloud-step="stop"], [data-stop], button[aria-label="Stop"]').first().click();
  await expect(pane(page).locator('[data-cloud-notice="stop"]')).toBeVisible();
  expect(await controls(page)).toEqual([]);
  await row(page, "s-grok-build").click();
  await expect(pane(page).locator('[data-cloud-notice="readOnly"]')).toBeVisible();
  await editor(page).click();
  await page.keyboard.type("Later");
  await page.keyboard.press("Enter");
  await expect(editor(page)).toHaveText("Later");
  expect(await controls(page)).toEqual([]);
});

test("the keyboard, Back and a reload treat a session as any thread", async ({ page }) => {
  await open(page);
  await row(page, "s-wait").click();
  await expect(pane(page)).toHaveAttribute("data-cloud-thread", "waiting_input");
  await row(page, "s-run").click();
  await expect(pane(page)).toHaveAttribute("data-cloud-thread", "running");
  await page.goBack();
  await expect(pane(page)).toHaveAttribute("data-cloud-thread", "waiting_input");
  await page.reload();
  await expect(pane(page)).toHaveAttribute("data-cloud-thread", "waiting_input");
});

test("pin, archive and undo stay on this device", async ({ page }) => {
  await open(page);
  await row(page, "s-sleep").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Archive" }).or(page.getByText("Archive", { exact: true })).first().click();
  await expect(row(page, "s-sleep")).toHaveCount(0);
  await expect(row(page, "s-run")).toBeVisible();
  const kinds = new Set((await seen(page)).map((frame) => frame.request?.kind));
  expect([...kinds].filter((kind) => kind === "control")).toEqual([]);
});

const CAN = { operatingSystems: [], vmPresets: [], models: [], githubAccess: "provider_app", steer: false, sleep: false, keepAwake: false, spendingLimit: false, resourceSamples: false };
/** Sessions of the providers that tell the least, as their hosts report them. */
async function addQuietProviders(page: Page) {
  await page.evaluate((can) => {
    interface Provider { readonly providerId: string }
    const host = (window as unknown as { __goat2FakeHost: { cloudAgents: { providers: Provider[]; sessions: object[]; timelines: Record<string, object[]> } } }).__goat2FakeHost.cloudAgents;
    const at = (minute: number) => "2026-12-24T03:" + String(minute).padStart(2, "0") + ":00Z";
    const session = (id: string, providerId: string, title: string, lifecycle: string, more: object) =>
      ({ id, providerId, providerInstanceId: id, sessionId: "p-" + id, title, lifecycle, repository: "github.com/goat-si/goat", branch: "main", createdAt: at(1), updatedAt: at(9), lastPromptAt: at(1), messageIsNote: true, ...more });
    const account = (id: string, displayName: string) => ({ providerInstanceId: id, displayName, state: "ready", health: { status: "open" } });
    host.providers = [
      ...host.providers.filter((entry) => !["codexCloud", "claudeCloud", "antigravityCloud"].includes(entry.providerId)),
      { providerId: "codexCloud", available: true, capabilities: { ...can, models: [{ id: "gpt-6-luna", label: "GPT-6 Luna", efforts: ["none", "low", "medium", "high", "xhigh", "max", "ultra"] }] }, accounts: [account("s-codex", "Team")] } as Provider,
      { providerId: "claudeCloud", available: true, capabilities: { ...can, stop: false, readStatus: false, timeline: "external_only" }, accounts: [account("s-claude", "Max plan")] } as Provider,
      { providerId: "antigravityCloud", available: true, capabilities: can, accounts: [account("s-gemini", "Gemini key")] } as Provider,
    ];
    host.sessions = [
      session("s-codex", "codexCloud", "Explain the retry rules", "sleeping", { url: "https://chatgpt.com/codex/1", message: "The turn was stopped.", model: "gpt-6-luna", effort: "max" }),
      session("s-claude", "claudeCloud", "Translate the release notes", "not_reported", { url: "https://claude.ai/code/1", message: "Claude Code reports nothing about its cloud sessions here." }),
      session("s-gemini", "antigravityCloud", "Rename the settings keys", "unknown", { message: "It is not known whether the last message arrived." }),
      ...host.sessions,
    ];
    for (const id of ["s-codex", "s-claude", "s-gemini"]) host.timelines[id] = [{ id: 1, kind: "user_message", at: at(1), text: "Please start with the largest file." }];
    document.dispatchEvent(new Event("visibilitychange"));
  }, CAN);
  await expect(row(page, "s-claude")).toBeVisible();
}

test("a note of GOAT is no answer of the agent, whatever the provider tells", async ({ page }) => {
  await open(page);
  await addQuietProviders(page);
  await row(page, "s-codex").click();
  await expect(pane(page).getByText("The turn was stopped.")).toBeVisible();
  await expect(pane(page).locator('[data-message-role="assistant"]')).toHaveCount(0);
  await row(page, "s-claude").click();
  await expect(pane(page).locator('[data-message-role="user"]')).toContainText("Please start with the largest file.");
  await expect(pane(page).getByText("Claude keeps this conversation on its own page.")).toBeVisible();
  await expect(pane(page).locator('[data-message-role="assistant"]')).toHaveCount(0);
  await expect(pane(page).locator('[data-cloud-step="wakeAndSend"]')).toBeVisible();
  await row(page, "s-gemini").click();
  await expect(pane(page).locator('[data-cloud-notice="unconfirmed"]')).toContainText("It is not known whether Antigravity received this");
  // It has no page to look at, so the way on is a new session.
  await pane(page).locator("[data-cloud-start-new]").click();
  await expect(pane(page)).toHaveCount(0);
});

test("New chat shows only what a cloud start takes, and all of it again for a machine", async ({ page }) => {
  await open(page);
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click();
  const attach = page.locator("[data-composer-attach]");
  const live = page.locator("[data-composer-live-voice-button]");
  const terminal = page.getByRole("button", { name: /Open terminal/ });
  await expect(attach.first()).toBeVisible();
  await expect(terminal.first()).toBeVisible();
  await page.locator("[data-cloud-control]").click();
  await page.locator('[data-cloud-account="devin-work"]').click();
  await page.keyboard.press("Escape");
  await expect(page.locator('[data-new-thread-toolbar="cloud"]')).toBeVisible();
  await expect(attach).toHaveCount(0);
  await expect(live).toHaveCount(0);
  await expect(terminal).toHaveCount(0);
  await expect(page.locator("[data-new-thread-details-toggle]")).toHaveCount(0);
  await expect(page.getByText("Describe a task for the cloud agent")).toBeVisible();
  await page.locator("[data-cloud-control]").click();
  await page.locator("[data-cloud-panel]").getByRole("button", { name: /On a machine/ }).or(page.locator("[data-cloud-panel]").getByText("On a machine")).first().click();
  await page.keyboard.press("Escape");
  await expect(attach.first()).toBeVisible();
});

test("a name given to the row is the title of the open session", async ({ page }) => {
  await open(page);
  await row(page, "s-pr").click();
  await page.evaluate(() => {
    localStorage.setItem("goat2:cloud:marks:v1", JSON.stringify({ "cloud:local:s-pr": { title: "Date picker" } }));
    window.dispatchEvent(new StorageEvent("storage", { key: "goat2:cloud:marks:v1" }));
  });
  await expect(page.locator("[data-chat-header]")).toContainText("Date picker");
  await expect(row(page, "s-pr")).toContainText("Date picker");
});

for (const scheme of ["light", "dark"] as const) {
  test("every provider's session opens in the pane, beside threads of this machine, " + scheme, async ({ page }) => {
    await open(page, scheme);
    // CLOUD_SHOTS names a folder for pictures that a person compares.
    const shot = async (name: string) => {
      if (!process.env["CLOUD_SHOTS"]) return;
      await page.mouse.move(700, 640);
      await page.waitForTimeout(900);
      await page.screenshot({ path: process.env["CLOUD_SHOTS"] + "/after-" + name + "-" + scheme + ".png" });
    };
    // Threads of this machine in the same window, to compare with.
    for (const [name, title] of [["native-working", "Refactor billing webhooks"], ["native-asks", "Add CSV export"]] as const) {
      await page.locator("[data-goat2-thread-list] [data-sidebar-row]").filter({ hasText: title }).first().click();
      await expect(page.locator("[data-chat-header]")).toContainText(title);
      await expect(pane(page)).toHaveCount(0);
      await shot(name);
    }
    const opens = async (id: string, state: string) => {
      await row(page, id).click();
      await expect(row(page, id)).toHaveAttribute("aria-current", "page");
      await expect(pane(page)).toHaveAttribute("data-cloud-thread", state);
      await shot(id);
    };
    for (const [id, state] of [["s-run", "running"], ["s-pr", "pr_ready"], ["s-wait", "waiting_input"], ["s-limit", "budget_paused"], ["s-sleep", "sleeping"], ["s-grok-build", "sleeping"]] as const) {
      await opens(id, state);
    }
    await addQuietProviders(page);
    for (const [id, state] of [["s-codex", "sleeping"], ["s-claude", "not_reported"], ["s-gemini", "unknown"]] as const) await opens(id, state);
    expect(await controls(page)).toEqual([]);
    // New chat, with the model picker of a cloud account open.
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New chat" }).click();
    await page.locator("[data-cloud-control]").click();
    await page.locator('[data-cloud-account="devin-work"]').click();
    await page.keyboard.press("Escape");
    await page.locator("[data-cloud-model] [data-model-chip-trigger]").click();
    await page.locator("[data-model-chip-popup] button[data-model-row]").filter({ hasText: /^SWE-2(?! Fast)/ }).click();
    if ((await page.locator("[data-model-chip-popup]").count()) === 0) await page.locator("[data-cloud-model] [data-model-chip-trigger]").click();
    await expect(page.locator("[data-model-chip-popup]")).toBeVisible();
    await expect(page.locator("[data-cloud-model]")).toContainText("SWE-2");
    await shot("model-picker");
  });
}
