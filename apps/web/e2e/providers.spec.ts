// Provider surfaces on the fake host (Part 2, lane P2-M): the GOAT 2 provider screens over the approved provider
// frames (docs/part2/provider-wire.md). Boards (design/paper/part2): 1PBB-2 list + detail, 1Q0P-2 sign-in, 1QAN-2
// catalog, 2LET-2 cloud opt-in, 2LEU-2 repair / install / accounts, 2LEV-2 first run, 1QM8-2 / 1QYE-2 pickers.
import { expect, test, type Page } from "@playwright/test";

test.use({ viewport: { width: 1440, height: 900 } });

const sent = (page: Page, type: string) =>
  page.evaluate((t) => (window as unknown as { __goat2Fake: { received: Array<Record<string, unknown>> } }).__goat2Fake.received.filter((f) => f.type === t), type);
const sidebar = (page: Page) => page.locator("[data-providers-sidebar]");
const main = (page: Page) => page.locator("[data-providers-main]");
const row = (page: Page, id: string) => sidebar(page).locator(`[data-provider-row="${id}"]`);

// Reviewer's open decision docks in the composer and keeps its input disabled (choice-only); tests that type dismiss it.
async function dismissDock(page: Page) {
  await page.locator("[data-chat-composer-top-drawer]").getByLabel("Dismiss question without answering").click();
  await expect(page.locator("[data-chat-composer-top-drawer]")).toHaveCount(0, { timeout: 10000 });
}

test("Providers lists the added providers with their state; every local kind is listed or in the catalog", async ({ page }) => {
  await page.goto("/?fake=1PBB-2");
  const rows: Array<[string, string]> = [
    ["codex", "CodexReady · 2 accounts"], ["claudeAgent", "ClaudeNeeds sign-in"],
    ["cursor", "CursorReady · Cursor account"], ["opencode", "OpenCodeReady · 3 providers"], ["antigravity", "AntigravityNeeds sign-in"],
    ["pi", "PiReady"], ["omo", "OmONeeds repair"], ["acp-kimi-code", "Kimi CodeReady"], ["acp-kilo", "KiloInstalling · 62%"],
  ];
  for (const [id, textContent] of rows) await expect(row(page, id), id).toHaveText(textContent);
  await expect(main(page).getByRole("heading")).toHaveText("Codex · Personal");
  await expect(main(page).locator("[data-provider-state]")).toHaveText("Ready · v0.167.0 · checked just now");
  await expect(main(page).getByLabel("Account")).toContainText("y•••@example.com · ChatGPT Pro");
  await expect(main(page).getByLabel("Models")).toContainText("GPT-6.1 Sol, GPT-6.1 Terra, GPT-6 Luna and 1 more");
  // Grok, fx and Muse Code are not added: the catalog has them, so all 11 local kinds are reachable.
  await sidebar(page).getByRole("button", { name: "Add a provider" }).click();
  for (const key of ["grok", "fx", "muse"]) await expect(main(page).locator(`[data-catalog-item="${key}"]`)).toBeVisible();
});

test("on/off in the header sends set_provider_instance; a provider switched off stays listed as Off", async ({ page }) => {
  await page.goto("/?fake=1PBB-2");
  await row(page, "cursor").click();
  await main(page).getByRole("switch", { name: "Cursor on" }).click();
  await expect(row(page, "cursor")).toHaveText("CursorOff");
  expect(await sent(page, "set_provider_instance")).toEqual([expect.objectContaining({ instanceId: "cursor", driver: "cursor", enabled: false })]);
  await main(page).getByRole("switch", { name: "Cursor on" }).click();
  await expect(row(page, "cursor")).toHaveText("CursorReady · Cursor account");
});

test("sign-in: Sign in starts the browser flow; when it finishes the account shows", async ({ page }) => {
  await page.goto("/?fake=2LET-2");
  await page.evaluate(() => { window.open = () => null; });
  await main(page).getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(main(page).getByText("Finish signing in in your browser.")).toBeVisible();
  expect(await sent(page, "provider_auth_start")).toEqual([expect.objectContaining({ instanceId: "claudeAgent" })]);
  await expect(row(page, "claudeAgent")).toHaveText("ClaudeSigning in");
  await page.evaluate(() => (window as unknown as { __goat2FakeProviders: { completeAuth(id: string): void } }).__goat2FakeProviders.completeAuth("claudeAgent"));
  await expect(main(page).getByRole("button", { name: "Sign out" })).toBeVisible();
  await expect(row(page, "claudeAgent")).toHaveText(/^ClaudeReady/);
});

test("credentials sign-in: another way -> API key; the key goes out once in provider_auth_respond and is never stored", async ({ page }) => {
  await page.goto("/?fake=2LET-2");
  await page.evaluate(() => { window.open = () => null; });
  await main(page).getByRole("button", { name: "Sign in", exact: true }).click();
  await main(page).getByRole("button", { name: "Use another way to sign in" }).click();
  await main(page).getByRole("button", { name: "API key", exact: true }).click();
  await expect(main(page).getByText("Enter your credentials.")).toBeVisible();
  const key = main(page).getByLabel("API key");
  await expect(key).toHaveAttribute("type", "password");
  await key.fill("sk-demo-123");
  await main(page).getByRole("button", { name: "Sign in", exact: true }).click();
  // The demo host never takes secrets (it refuses auth responses and redacts them in its log); the real host hands
  // them to the driver. The refusal shows as a sentence.
  await expect(main(page).getByRole("alert")).toContainText("not available in the demo host");
  const responds = await sent(page, "provider_auth_respond");
  expect(responds).toEqual([expect.objectContaining({ instanceId: "claudeAgent", response: expect.objectContaining({ type: "credentials" }) })]);
  expect(JSON.stringify(responds)).toContain("apiKey");
  expect(JSON.stringify(responds)).not.toContain("sk-demo-123");
  expect(await page.evaluate(() => JSON.stringify(localStorage))).not.toContain("sk-demo-123");
  await expect(key).toHaveValue("");
});

test("typed sign-in values never carry over: Cancel and switching providers clear them", async ({ page }) => {
  await page.goto("/?fake=2LET-2");
  await page.evaluate(() => { window.open = () => null; });
  const startApiKey = async () => {
    await main(page).getByRole("button", { name: /^(Sign in|Change account)$/ }).first().click();
    await main(page).getByRole("button", { name: "Use another way to sign in" }).click();
    await main(page).getByRole("button", { name: "API key", exact: true }).click();
  };
  await startApiKey();
  await main(page).getByLabel("API key").fill("sk-first");
  await main(page).getByRole("button", { name: "Cancel" }).click();
  await startApiKey();
  await expect(main(page).getByLabel("API key")).toHaveValue("");
  await main(page).getByLabel("API key").fill("sk-second");
  await row(page, "cursor").click();
  await row(page, "claudeAgent").click();
  await expect(main(page).getByLabel("API key")).toHaveValue("");
});

test("browser consent and terminal steps answer through provider_auth_respond", async ({ page }) => {
  await page.goto("/?fake=2LET-2");
  await page.evaluate(() => { (window as unknown as { __opened: string[] }).__opened = []; window.open = (u?: string | URL) => { (window as unknown as { __opened: string[] }).__opened.push(String(u)); return null; }; });
  const another = async (name: string) => {
    await main(page).getByRole("button", { name: "Sign in", exact: true }).click();
    await main(page).getByRole("button", { name: "Use another way to sign in" }).click();
    await page.evaluate(() => { (window as unknown as { __opened: string[] }).__opened = []; }); // the plain browser flow above opened its page
    await main(page).getByRole("button", { name, exact: true }).click();
  };
  await another("Browser with consent");
  await expect(main(page)).toContainText("Allow Claude to open its sign-in page?");
  // The step carries a sign-in link too; nothing opens before Allow.
  expect(await page.evaluate(() => (window as unknown as { __opened: string[] }).__opened)).toEqual([]);
  await main(page).getByRole("button", { name: "Decline" }).click();
  await expect.poll(async () => (await sent(page, "provider_auth_respond")).at(-1)).toEqual(expect.objectContaining({ response: { type: "browser", action: "decline" } }));
  await main(page).getByRole("button", { name: "Cancel" }).click();
  await another("Terminal");
  await expect(main(page)).toContainText("Paste the code from the browser:");
  await main(page).getByLabel("Type into the sign-in terminal").fill("ABC-123");
  await main(page).getByRole("button", { name: "Send" }).click();
  await expect.poll(async () => (await sent(page, "provider_auth_respond")).at(-1)).toEqual(expect.objectContaining({ response: expect.objectContaining({ type: "terminal" }) }));
  await expect(main(page).getByLabel("Type into the sign-in terminal")).toHaveValue("");
});

test("ACP URL auth: Continue authentication accepts the engine's sign-in link", async ({ page }) => {
  await page.goto("/?fake=1Q0P-2");
  await page.evaluate(() => { window.open = () => null; });
  await expect(main(page)).toContainText("Sign in with Google to see Antigravity limits.");
  await main(page).getByRole("button", { name: "Continue authentication" }).click();
  await expect.poll(() => sent(page, "accept_acp_registry_url_auth")).toEqual([expect.objectContaining({ instanceId: "antigravity", elicitationId: "agy-signin-1" })]);
});

test("ACP URL auth: a link the host no longer accepts is not opened; the reason shows", async ({ page }) => {
  await page.goto("/?fake=1Q0P-2");
  await page.evaluate(() => {
    (window as unknown as { __opened: string[] }).__opened = [];
    window.open = (url?: string | URL) => { (window as unknown as { __opened: string[] }).__opened.push(String(url)); return null; };
    // The engine replaced its sign-in request; the page still shows the old one.
    type Probe = { auth: { action?: { elicitationId: string } } };
    const fake = (window as unknown as { __goat2FakeProviders: { entries: Array<{ instanceId: string; probe: Probe }> } }).__goat2FakeProviders;
    const e = fake.entries.find((x) => x.instanceId === "antigravity")!; // fake frames share objects with the page: replace, never mutate
    e.probe = { ...e.probe, auth: { ...e.probe.auth, action: { ...e.probe.auth.action!, elicitationId: "agy-signin-2" } } };
  });
  await main(page).getByRole("button", { name: "Continue authentication" }).click();
  await expect(main(page).getByRole("alert")).toHaveText("This sign-in link is no longer valid. Check again to get a new one.");
  expect(await page.evaluate(() => (window as unknown as { __opened: string[] }).__opened)).toEqual([]);
});

test("cloud counterparts are opt-in and off; cloud runs come later", async ({ page }) => {
  await page.goto("/?fake=2LET-2");
  const cloud = main(page).getByLabel("Also run in the cloud");
  await expect(cloud).toContainText("Claude Cloud");
  await expect(cloud.getByRole("switch", { name: "Claude Cloud on" })).toBeDisabled();
  await expect(cloud.getByRole("switch", { name: "Claude Cloud on" })).toHaveAttribute("aria-checked", "false");
});

test("catalog: Add an installed provider, Install and add a missing one, install two registry agents", async ({ page }) => {
  await page.goto("/?fake=1QAN-2");
  const item = (key: string) => main(page).locator(`[data-catalog-item="${key}"]`);
  await expect(item("codex")).toContainText("Already added: 2 accounts.");
  await item("grok").getByRole("button", { name: "Add" }).click();
  await expect(row(page, "grok")).toHaveText("GrokReady · SuperGrok");
  await expect(main(page).getByRole("heading")).toHaveText("Grok");
  await sidebar(page).getByRole("button", { name: "Add a provider" }).click();
  await item("muse").getByRole("button", { name: "Install and add" }).click();
  await expect(row(page, "muse")).toContainText("Installing");
  expect(await sent(page, "provider_install_start")).toEqual([expect.objectContaining({ instanceId: "muse" })]);
  // Instance ids follow v1's rule (acpRegistry_<slug of the name>), never the raw agent id.
  for (const [id, name, instanceId] of [["kiro", "Kiro CLI", "acpRegistry_kiro_cli"], ["qwen-code", "Qwen Code", "acpRegistry_qwen_code"]] as const) {
    await sidebar(page).getByRole("button", { name: "Add a provider" }).click();
    await main(page).getByLabel("Search providers and agents").fill(name.split(" ")[0]!);
    await item(`acp:${id}`).getByRole("button", { name: "Install and add" }).click();
    await expect(row(page, instanceId)).toContainText(name);
  }
  expect((await sent(page, "prepare_acp_registry_agent")).map((f) => f.agentId)).toEqual(["kiro", "qwen-code"]);
  expect(await sent(page, "set_provider_instance")).toEqual([
    expect.objectContaining({ instanceId: "grok", enabled: true }), expect.objectContaining({ instanceId: "muse", enabled: true }),
    expect.objectContaining({ instanceId: "acpRegistry_kiro_cli", driver: "acpRegistry", acpAgentId: "kiro", enabled: true }),
    expect.objectContaining({ instanceId: "acpRegistry_qwen_code", driver: "acpRegistry", acpAgentId: "qwen-code", enabled: true }),
  ]);
  await sidebar(page).getByRole("button", { name: "Add a provider" }).click();
  await main(page).getByRole("button", { name: "Cloud", exact: true }).click();
  await expect(item("devinCloud").getByRole("button", { name: "Add" })).toBeDisabled();
});

test("another account: a separate Codex instance (own home on the host); other drivers wait; repair is one provider command", async ({ page }) => {
  await page.goto("/?fake=1PBB-2");
  await page.evaluate(() => { window.open = () => null; });
  await main(page).getByRole("button", { name: "Add another account" }).click();
  await page.getByRole("dialog").getByLabel("Account name").fill("Side");
  await page.keyboard.press("Enter");
  await expect(row(page, "codex")).toContainText("3 accounts");
  expect(await sent(page, "set_provider_instance")).toEqual([expect.objectContaining({ instanceId: "codex-3", driver: "codex", enabled: true, displayName: "Side" })]);
  await page.evaluate(() => (window as unknown as { __goat2FakeProviders: { completeAuth(id: string, email: string): void } }).__goat2FakeProviders.completeAuth("codex-3", "side@example.com"));
  await page.getByRole("dialog").getByRole("button", { name: "Done" }).click();
  await expect(main(page).getByRole("heading")).toHaveText("Codex · Side");
  await expect(row(page, "codex")).toHaveAttribute("aria-current", "page");
  // Claude and Antigravity keep a home per instance too (goat2 2fcdd7d).
  await row(page, "claudeAgent").click();
  await expect(main(page).getByRole("button", { name: "Add another account" })).toBeEnabled();
  // Grok and Cursor joined them (goat2 f1ddd3b); OpenCode still waits.
  await row(page, "opencode").click();
  await expect(main(page).getByRole("button", { name: "Add another account" })).toBeDisabled();
  await expect(main(page)).toContainText("Separate OpenCode accounts come with a later GOAT 2 update.");
  await row(page, "omo").click();
  await expect(main(page)).toContainText("OmO can’t start: runtime target missing.");
  await main(page).getByRole("button", { name: "Reinstall" }).click();
  expect(await sent(page, "provider_install_start")).toEqual([expect.objectContaining({ instanceId: "omo" })]);
});

test("Remove from list: a registry agent is switched off and leaves the list; adding it again brings it back", async ({ page }) => {
  await page.goto("/?fake=1PBB-2");
  await row(page, "acp-kimi-code").click();
  await main(page).getByRole("button", { name: "More" }).click();
  await main(page).getByRole("menuitem", { name: "Remove from list" }).click();
  await expect(row(page, "acp-kimi-code")).toHaveCount(0);
  expect(await sent(page, "set_provider_instance")).toEqual([expect.objectContaining({ instanceId: "acp-kimi-code", enabled: false })]);
  await sidebar(page).getByRole("button", { name: "Add a provider" }).click();
  await main(page).locator('[data-catalog-item="acp:kimi-code"]').getByRole("button", { name: "Install and add" }).click();
  await expect(row(page, "acp-kimi-code")).toBeVisible();
});

test("keyboard: provider controls show a focus ring", async ({ page }) => {
  await page.goto("/?fake=1PBB-2");
  await row(page, "codex").focus();
  await page.keyboard.press("Tab");
  const outline = await page.evaluate(() => getComputedStyle(document.activeElement!).outlineStyle);
  expect(outline).toBe("solid");
});

test("first run: lists what is on this Mac; Add all adds them", async ({ page }) => {
  await page.goto("/?fake=2LEV-2");
  await expect(main(page)).toContainText("No providers yet");
  await expect(main(page)).toContainText("Installed · signed in as y•••@example.com");
  await main(page).getByRole("button", { name: "Add all 3" }).click();
  await expect(row(page, "codex")).toBeVisible();
  await expect(row(page, "claudeAgent")).toBeVisible();
  await expect(row(page, "cursor")).toBeVisible();
  expect((await sent(page, "set_provider_instance")).map((f) => f.instanceId)).toEqual(["codex", "claudeAgent", "cursor"]);
});

test("composer picker v2: one chip opens one panel; effort and speed follow the picked model and change the bot thread", async ({ page }) => {
  await page.goto("/?fake=2R-1");
  await page.evaluate(() => { window.open = () => null; });
  const chip = page.getByRole("button", { name: /^Reviewer model:/ });
  await expect(chip).toHaveText("6.1 Sol · High");
  // No separate effort control any more (Jun 2026-11-30): the chip is the only trigger.
  await expect(page.getByRole("button", { name: /reasoning:/ })).toHaveCount(0);
  await chip.click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  // No option rows and no sign-in banner in the list; a provider that needs you has a red dot on its rail icon.
  await expect(picker).not.toContainText("need sign-in");
  await expect(picker.getByRole("button", { name: "Claude (needs you)" }).locator("[data-status-dot]")).toBeVisible();
  // GPT-6.1 Sol offers Standard | Fast | Ultrafast; the effort column shows its step.
  const speed = picker.getByRole("group", { name: "Speed" });
  await expect(speed.getByRole("button")).toHaveText(["Standard", "Fast", "Ultrafast"]);
  await expect(picker.locator("[data-effort-column]")).toContainText("High");
  // Effort and speed have their own places, so they never come back as option rows.
  await expect(picker.locator("[data-option-row]")).toHaveCount(0);
  await picker.getByRole("group", { name: "Codex", exact: true }).getByRole("button", { name: "GPT-6.1 Terra", exact: true }).click();
  await expect(page.getByRole("button", { name: "Reviewer model: gpt-6.1-terra" })).toBeVisible();
  expect(await sent(page, "change_thread")).toEqual([expect.objectContaining({ threadId: "t-reviewer", modelSelection: { instanceId: "codex", model: "gpt-6.1-terra" } })]);
  // The panel stays open and follows the picked model: Terra offers Standard | Fast only.
  await expect(speed.getByRole("button")).toHaveText(["Standard", "Fast"]);
  const slider = picker.getByRole("slider", { name: "Effort" });
  await expect(slider).toHaveAttribute("aria-orientation", "vertical");
  await slider.focus();
  await page.keyboard.press("ArrowDown");
  await expect.poll(async () => (await sent(page, "change_thread")).at(-1)).toEqual(expect.objectContaining({
    modelSelection: { instanceId: "codex", model: "gpt-6.1-terra", options: [{ id: "reasoningEffort", value: "medium" }] } }));
  await expect(picker.locator("[data-effort-column]")).toContainText("Medium");
  await speed.getByRole("button", { name: "Fast", exact: true }).click();
  await expect.poll(async () => (await sent(page, "change_thread")).at(-1)).toEqual(expect.objectContaining({
    modelSelection: { instanceId: "codex", model: "gpt-6.1-terra", options: [{ id: "reasoningEffort", value: "medium" }, { id: "serviceTier", value: "fast" }] } }));
  await expect(speed.getByRole("button", { name: "Fast", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("button", { name: /^Reviewer model:/ })).toHaveText("6.1 Terra · Medium");
  await expect(page.locator("[data-model-chip-speed=fast]")).toBeVisible();
  await picker.getByRole("group", { name: "Codex", exact: true }).getByRole("button", { name: "Add GPT-6 Luna to favorites" }).click();
  await picker.getByRole("button", { name: "Favorites", exact: true }).click();
  await expect(picker.getByRole("group", { name: "Favorites" }).getByRole("listitem")).toHaveCount(1);
  // The pick persists: the thread reports it back, and the panel opens on it again.
  await page.keyboard.press("Escape");
  await expect(picker).toHaveCount(0);
  await page.getByRole("button", { name: /^Reviewer model:/ }).click();
  await expect(picker.locator("[data-effort-column]")).toContainText("Medium");
  await expect(speed.getByRole("button", { name: "Fast", exact: true })).toHaveAttribute("aria-pressed", "true");
});

test("composer picker v2: the effort column and speed row show only what the model offers", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  // A new thread picks across providers (a started one keeps its provider, gap G9).
  await page.getByRole("button", { name: "New thread" }).first().click();
  await page.getByRole("button", { name: "New thread model: gpt-6.1-sol" }).click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  await picker.getByRole("button", { name: "Cursor", exact: true }).click();
  // Cursor's Composer 2 has v1's Fast switch and no reasoning steps: Standard | Fast, no effort column.
  await picker.getByRole("button", { name: "Composer 2", exact: true }).click();
  await expect(picker.getByRole("group", { name: "Speed" }).getByRole("button")).toHaveText(["Standard", "Fast"]);
  await expect(picker.locator("[data-effort-column]")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "New thread model: composer-2" })).toHaveText("Composer 2");
  // Auto offers neither: no effort column, no speed row.
  await picker.getByRole("button", { name: "Auto", exact: true }).click();
  await expect(page.getByRole("button", { name: "New thread model: auto" })).toBeVisible();
  await expect(picker.locator("[data-effort-column]")).toHaveCount(0);
  await expect(picker.locator("[data-speed-row]")).toHaveCount(0);
});

test("model list: single-provider tab view, no search autofocus, dedicated Favorites tab, cross-provider search, and arrow-key navigation (GOAT 1 parity)", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.getByRole("button", { name: "New thread" }).first().click();
  await page.getByRole("button", { name: "New thread model: gpt-6.1-sol" }).click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  const search = picker.getByRole("textbox", { name: "Search models" });
  // Opening the picker does not auto-focus the search box.
  await expect(search).not.toBeFocused();
  // With an empty search, ONLY the selected model's provider tab is rendered (never concatenated with other providers).
  const initialSections = await picker.locator("[data-model-section]").evaluateAll((els) => els.map((e) => e.getAttribute("data-model-section")));
  const rail = await picker.getByRole("group", { name: "Providers" }).getByRole("button").evaluateAll((els) => els.map((e) => e.getAttribute("aria-label")));
  expect(initialSections).toEqual(["codex"]);
  expect(rail.indexOf("Cursor")).toBeLessThan(rail.indexOf("Kimi Code"));
  await expect(picker.getByRole("group", { name: "Cursor" })).toHaveCount(0);
  // The current model keeps its check; the rail starts on its provider.
  await expect(picker.getByRole("group", { name: "Codex", exact: true }).getByRole("button", { name: "GPT-6.1 Sol", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(picker.getByRole("button", { name: "Codex", exact: true })).toHaveAttribute("aria-pressed", "true");
  // Clicking Favorites opens the dedicated Favorites tab with an empty-state message when 0 models are starred.
  await picker.getByRole("button", { name: "Favorites", exact: true }).click();
  await expect(picker.getByRole("button", { name: "Favorites", exact: true })).toHaveAttribute("aria-pressed", "true");
  expect(await picker.locator("[data-model-section]").evaluateAll((els) => els.map((e) => e.getAttribute("data-model-section")))).toEqual(["favorites"]);
  await expect(picker.getByRole("group", { name: "Favorites" })).toContainText("Star a model to keep it here.");
  // Clicking a provider rail icon switches cleanly to ONLY that provider's tab.
  await picker.getByRole("button", { name: "Kimi Code", exact: true }).click();
  await expect(picker.getByRole("button", { name: "Kimi Code", exact: true })).toHaveAttribute("aria-pressed", "true");
  expect(await picker.locator("[data-model-section]").evaluateAll((els) => els.map((e) => e.getAttribute("data-model-section")))).toEqual(["acp-kimi-code"]);
  await expect(picker.getByRole("group", { name: "Kimi Code" }).getByRole("button", { name: "Kimi default", exact: true })).toBeVisible();
  // Search filters across unlocked providers, grouped by provider.
  await search.fill("default");
  await expect(picker.getByRole("group", { name: "Kimi Code" }).getByRole("button", { name: "Kimi default", exact: true })).toBeVisible();
  await expect(picker.getByRole("group", { name: "Pi" })).toBeVisible();
  await expect(picker.getByRole("group", { name: "Codex", exact: true })).toHaveCount(0);
  // Clearing search returns to the active single-provider tab; switching back to Codex lets arrow keys walk its list.
  await search.fill("");
  expect(await picker.locator("[data-model-section]").evaluateAll((els) => els.map((e) => e.getAttribute("data-model-section")))).toEqual(["acp-kimi-code"]);
  await picker.getByRole("button", { name: "Codex", exact: true }).click();
  await search.focus();
  await page.keyboard.press("ArrowDown");
  const first = await page.evaluate(() => document.activeElement?.textContent);
  await page.keyboard.press("ArrowDown");
  const second = await page.evaluate(() => document.activeElement?.textContent);
  expect(first).toBeTruthy();
  expect(second).not.toBe(first);
  await page.keyboard.press("Enter");
  await expect.poll(async () => (await page.getByRole("button", { name: /^New thread model:/ }).getAttribute("aria-label")) ?? "").not.toBe("New thread model: gpt-6.1-sol");
});

test("model list: a red-dot provider offers its sign-in in place of its list, its models dimmed and not pickable", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.evaluate(() => { window.open = () => null; });
  // A new thread has not started, so every provider is open to it.
  await page.getByRole("button", { name: "New thread" }).first().click();
  await page.getByRole("button", { name: "New thread model: gpt-6.1-sol" }).click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  await picker.getByRole("button", { name: "Claude (needs you)" }).click();
  // The strip's sentence wraps inside the picker (the chip's one-line rule stops at its trigger, gap G10 review).
  const body = picker.locator("[data-needs-you-copy]");
  await expect(body).toHaveText("Sign in to Claude to use these models.");
  expect(await body.evaluate((el) => el.scrollWidth <= el.clientWidth && getComputedStyle(el).whiteSpace !== "nowrap")).toBe(true);
  await expect(picker.getByRole("button", { name: "Claude Opus 5.5", exact: true })).toBeDisabled();
  await picker.getByRole("group", { name: "Claude" }).getByRole("button", { name: "Sign in", exact: true }).click();
  await expect.poll(() => sent(page, "provider_auth_start")).toEqual([expect.objectContaining({ instanceId: "claudeAgent" })]);
  await expect(main(page).getByRole("heading")).toHaveText("Claude");
  await expect(main(page).getByText("Finish signing in in your browser.")).toBeVisible();
});

test("bot settings: the same picker changes the main bot's model", async ({ page }) => {
  await page.goto("/?fake=1QYE-2");
  await page.getByRole("button", { name: "GOAT model: gpt-6.1-sol" }).click();
  await page.getByRole("dialog", { name: "Choose a model" }).getByRole("group", { name: "Codex", exact: true }).getByRole("button", { name: "GPT-6 Luna", exact: true }).click();
  await expect(page.getByRole("button", { name: "GOAT model: gpt-6-luna" })).toBeVisible();
  expect(await sent(page, "change_thread")).toEqual([expect.objectContaining({ threadId: "t-main", modelSelection: { instanceId: "codex", model: "gpt-6-luna" } })]);
});

test("thread view: the composer picker changes the open thread's model; a new thread starts on the picked model", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.getByRole("button", { name: /model: gpt-6\.1-sol$/ }).click();
  await page.getByRole("dialog", { name: "Choose a model" }).getByRole("group", { name: "Codex", exact: true }).getByRole("button", { name: "GPT-6.1 Terra", exact: true }).click();
  expect(await sent(page, "change_thread")).toEqual([expect.objectContaining({ threadId: "t-billing", modelSelection: { instanceId: "codex", model: "gpt-6.1-terra" } })]);
  await page.keyboard.press("Escape"); // the panel stays open after a pick (picker v2)
  await page.getByRole("button", { name: "New thread" }).first().click();
  await page.getByRole("button", { name: "New thread model: gpt-6.1-sol" }).click();
  await page.getByRole("dialog", { name: "Choose a model" }).getByRole("group", { name: "Codex", exact: true }).getByRole("button", { name: "GPT-6 Luna", exact: true }).click();
  await expect(page.getByRole("button", { name: "New thread model: gpt-6-luna" })).toBeVisible();
  await page.getByRole("textbox", { name: "Message" }).fill("hello");
  await page.keyboard.press("Enter");
  await expect.poll(() => sent(page, "start_thread")).toEqual([expect.objectContaining({ modelSelection: { instanceId: "codex", model: "gpt-6-luna" } })]);
});

test("a started thread keeps its provider: other providers are disabled with v1's reason, a new thread picks freely (gap G9)", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.getByRole("button", { name: /model: gpt-6\.1-sol$/ }).click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  const reason = "Cursor is unavailable in this thread. Start a new thread to switch providers.";
  const cursor = picker.getByRole("button", { name: reason, exact: true });
  await expect(cursor).toHaveAttribute("aria-disabled", "true");
  // Clicking it does not open Cursor's tab, and no search reaches another provider's models.
  await cursor.click({ force: true });
  await expect(cursor).toHaveAttribute("aria-pressed", "false");
  await expect(picker.getByRole("button", { name: "Codex", exact: true })).toHaveAttribute("aria-pressed", "true");
  await picker.getByRole("textbox", { name: "Search models" }).fill("Composer");
  await expect(picker).toContainText("No model matches.");
  // Both Codex accounts share one Codex home, so both stay open (v1's codex:home continuation group; GOAT 2 locks by driver).
  await picker.getByRole("textbox", { name: "Search models" }).fill("Terra");
  // Search keeps a header per provider (owner 2026-11-30).
  await expect(picker.getByRole("group", { name: "Codex · Personal" }).getByRole("button", { name: "GPT-6.1 Terra", exact: true })).toBeVisible();
  await expect(picker.getByRole("group", { name: "Codex · Work" }).getByRole("button", { name: "GPT-6.1 Terra", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  // A new thread has not started: nothing is locked.
  await page.getByRole("button", { name: "New thread" }).first().click();
  await page.getByRole("button", { name: "New thread model: gpt-6.1-sol" }).click();
  await expect(page.getByRole("dialog", { name: "Choose a model" }).locator("[data-locked-out]")).toHaveCount(0);
});

test("bot panel edit opens the bot's settings page", async ({ page }) => {
  await page.goto("/?fake=2R-1");
  await page.getByRole("button", { name: "Reviewer settings" }).click();
  await expect(page.locator("[data-bot-settings]")).toContainText("Reviewer");
});

test("Settings: the sidebar is the settings nav; Providers and Bots open in the main pane", async ({ page }) => {
  await page.goto("/?fake=1PBB-2");
  const nav = page.locator("[data-settings-nav]");
  await expect(nav.getByRole("button", { name: "Providers" })).toHaveAttribute("aria-current", "page");
  await expect(sidebar(page)).toBeVisible(); // the provider list column sits in the main pane
  await nav.getByRole("button", { name: "Bots" }).click();
  await expect(page.locator("[data-bot-settings]")).toContainText("GOAT");
  await nav.getByRole("button", { name: "Providers" }).click();
  await expect(row(page, "codex")).toBeVisible();
});

test("a slow host: quick picks build on each other and a message stays in the composer until the change is answered", async ({ page }) => {
  await page.goto("/?fake=2R-1&latency=300");
  await dismissDock(page);
  const chip = () => page.getByRole("button", { name: /^Reviewer model:/ });
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  await chip().click();
  await picker.getByRole("group", { name: "Codex", exact: true }).getByRole("button", { name: "GPT-6.1 Terra", exact: true }).click();
  await picker.getByRole("slider", { name: "Effort" }).focus(); // before the host answered
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Escape");
  const box = page.getByRole("textbox").first();
  await box.fill("go");
  await page.keyboard.press("Enter");
  // While the changes are pending the message stays in the composer, nothing is sent, and the chip says why.
  expect(await sent(page, "send_input")).toHaveLength(0);
  await expect(page.getByRole("status").filter({ hasText: "Applying model…" })).toBeVisible();
  await expect(box).toHaveText("go");
  // Once the host answered both changes, Enter sends.
  await expect.poll(() => page.getByRole("button", { name: /^Reviewer model:/ }).textContent()).toBe("6.1 Terra · Medium");
  await page.waitForTimeout(700);
  await box.press("Enter");
  await expect.poll(async () => (await sent(page, "send_input")).length).toBe(1);
  const frames = await page.evaluate(() => (window as unknown as { __goat2Fake: { received: Array<{ type: string; modelSelection?: unknown }> } }).__goat2Fake.received
    .filter((f) => f.type === "change_thread" || f.type === "send_input").map((f) => f.type === "change_thread" ? f.modelSelection : "send_input"));
  expect(frames).toEqual([
    { instanceId: "codex", model: "gpt-6.1-terra" },
    { instanceId: "codex", model: "gpt-6.1-terra", options: [{ id: "reasoningEffort", value: "medium" }] },
    "send_input",
  ]);
});

test("a refused model change keeps the message in the composer instead of sending it on the old model", async ({ page }) => {
  await page.goto("/?fake=2R-1&latency=200");
  await dismissDock(page);
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: Record<string, unknown> }).__goat2Fake as unknown as {
      command: (f: { type: string; reqId: string }) => unknown; emit: (f: unknown) => void;
    };
    const original = fake.command.bind(fake);
    fake.command = (f) => f.type === "change_thread"
      ? fake.emit({ type: "command_result", reqId: f.reqId, ok: false, error: { code: "failed_precondition", reason: "model_unavailable", message: "That model is not available.", retryable: false } })
      : original(f);
  });
  await page.getByRole("button", { name: /^Reviewer model:/ }).click();
  await page.getByRole("dialog", { name: "Choose a model" }).getByRole("group", { name: "Codex", exact: true }).getByRole("button", { name: "GPT-6.1 Terra", exact: true }).click();
  const box = page.getByRole("textbox").first();
  await box.fill("run this on terra");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("alert").filter({ hasText: "That model is not available." })).toBeVisible();
  await expect(box).toHaveText("run this on terra");
  expect(await sent(page, "send_input")).toEqual([]);
});

test("Details: program, home and variables by name; a value goes out once and is never shown or stored", async ({ page }) => {
  await page.goto("/?fake=1PBB-2");
  await expect(main(page).getByRole("button", { name: /^Details/ })).toContainText("Program /Users/you/.local/bin/codex · 2 variables · id codex");
  await main(page).getByRole("button", { name: /^Details/ }).click();
  await expect(main(page)).toContainText("HTTPS_PROXY");
  await main(page).getByRole("button", { name: "Remove OPENAI_ORG_ID" }).click();
  await expect.poll(async () => (await sent(page, "set_provider_instance")).at(-1)).toEqual(expect.objectContaining({ instanceId: "codex", environment: [{ name: "OPENAI_ORG_ID", value: null }] }));
  // The demo host keeps no settings (lane C: it refuses config/environment); the refusal shows as a sentence.
  await expect(main(page).getByRole("alert")).toContainText("not available in the demo host");
  await main(page).getByLabel("Variable name").fill("MY_TOKEN");
  await main(page).getByLabel("Variable value").fill("secret-value-123");
  await main(page).getByRole("button", { name: "Add", exact: true }).click();
  await expect(main(page).getByLabel("Variable value")).toHaveValue("");
  const frames = JSON.stringify(await sent(page, "set_provider_instance"));
  expect(frames).toContain("MY_TOKEN");
  expect(frames).not.toContain("secret-value-123");
  expect(await page.evaluate(() => JSON.stringify(localStorage))).not.toContain("secret-value-123");
});

test("Details: a path the host refuses stays in the field with the reason", async ({ page }) => {
  await page.goto("/?fake=1PBB-2");
  await main(page).getByRole("button", { name: /^Details/ }).click();
  await main(page).getByLabel("Program path").fill("~/bin/codex-dev");
  await main(page).getByRole("button", { name: "Set", exact: true }).first().click();
  await expect(main(page).getByRole("alert")).toContainText("not available in the demo host");
  await expect(main(page).getByLabel("Program path")).toHaveValue("~/bin/codex-dev");
});

test("catalog: one add at a time, so two registry agents never pick the same instance id", async ({ page }) => {
  await page.goto("/?fake=1QAN-2&latency=800");
  const item = (key: string) => main(page).locator(`[data-catalog-item="${key}"]`);
  await item("acp:kiro").getByRole("button", { name: "Install and add" }).click();
  await expect(item("acp:kiro").getByRole("button", { name: "Installing\u2026" })).toBeDisabled();
  await expect(item("acp:qwen-code").getByRole("button", { name: "Install and add" })).toBeDisabled(); // before the host answered
  await expect(row(page, "acpRegistry_kiro_cli")).toContainText("Kiro CLI");
  expect((await sent(page, "prepare_acp_registry_agent")).map((f) => f.agentId)).toEqual(["kiro"]);
});

test("catalog: closing and reopening it while an add runs keeps every action locked", async ({ page }) => {
  await page.goto("/?fake=1QAN-2&latency=1500");
  const item = (key: string) => main(page).locator(`[data-catalog-item="${key}"]`);
  await item("acp:kiro").getByRole("button", { name: "Install and add" }).click();
  await row(page, "codex").click(); // leave the catalog before the host answered
  await sidebar(page).getByRole("button", { name: "Add a provider" }).click();
  await expect(item("acp:kiro").getByRole("button", { name: "Installing\u2026" })).toBeDisabled();
  await expect(item("acp:qwen-code").getByRole("button", { name: "Install and add" })).toBeDisabled();
  await expect(row(page, "acpRegistry_kiro_cli")).toContainText("Kiro CLI");
  expect((await sent(page, "prepare_acp_registry_agent")).map((f) => f.agentId)).toEqual(["kiro"]);
});

test("catalog: a refusal that arrives after the catalog was reopened still shows there", async ({ page }) => {
  await page.goto("/?fake=1QAN-2&latency=1200");
  await page.evaluate(() => {
    const fake = (window as unknown as { __goat2Fake: Record<string, unknown> }).__goat2Fake as unknown as {
      command: (f: { type: string; reqId: string; acpAgentId?: string }) => unknown; emit: (f: unknown) => void;
    };
    const original = fake.command.bind(fake);
    fake.command = (f) => f.type === "set_provider_instance" && f.acpAgentId === "kiro"
      ? fake.emit({ type: "command_result", reqId: f.reqId, ok: false, error: { code: "invalid_request", reason: "invalid_request", message: "acpRegistry_kiro_cli already runs agent other; it cannot become kiro", retryable: false } })
      : original(f);
  });
  const item = (key: string) => main(page).locator(`[data-catalog-item="${key}"]`);
  await item("acp:kiro").getByRole("button", { name: "Install and add" }).click();
  await row(page, "codex").click(); // leave before the host answered
  await sidebar(page).getByRole("button", { name: "Add a provider" }).click();
  await expect(main(page).getByText("acpRegistry_kiro_cli already runs agent other; it cannot become kiro")).toBeVisible();
  await expect(item("acp:qwen-code").getByRole("button", { name: "Install and add" })).toBeEnabled();
});

test("composer picker v2: options other than effort and speed keep their controls and go out with the thread (review P1)", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.getByRole("button", { name: "New thread" }).first().click();
  await page.getByRole("button", { name: "New thread model: gpt-6.1-sol" }).click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  await picker.getByRole("button", { name: "Kimi Code", exact: true }).click();
  await picker.getByRole("button", { name: "Kimi default", exact: true }).click();
  await expect(picker.locator("[data-effort-column]")).toHaveCount(0);
  await expect(picker.locator("[data-speed-row]")).toHaveCount(0);
  const mode = picker.getByRole("group", { name: "Mode" });
  await expect(mode.getByRole("button")).toHaveText(["Ask", "Code"]);
  await mode.getByRole("button", { name: "Code" }).click();
  const web = picker.getByRole("switch", { name: "Web search" });
  await expect(web).not.toBeChecked();
  await web.click();
  await expect(web).toBeChecked();
  await page.keyboard.press("Escape");
  await page.getByRole("textbox", { name: "Message" }).fill("hello");
  await page.keyboard.press("Enter");
  await expect.poll(() => sent(page, "start_thread")).toEqual([expect.objectContaining({
    modelSelection: { instanceId: "acp-kimi-code", model: "default", options: [{ id: "mode", value: "code" }, { id: "webSearch", value: true }] } })]);
});

test("composer: v1's Fast switch is the speed row's Standard | Fast; Fast goes out with the new thread", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  // A new thread picks across providers (a started one keeps its provider, gap G9).
  await page.getByRole("button", { name: "New thread" }).first().click();
  await page.getByRole("button", { name: "New thread model: gpt-6.1-sol" }).click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  await picker.getByRole("button", { name: "Cursor", exact: true }).click();
  await picker.getByRole("button", { name: "Composer 2", exact: true }).click();
  // Cursor reports Fast on as its default; v1 shows it off until chosen (withImplicitFastModeDefault).
  const speed = picker.getByRole("group", { name: "Speed" });
  await expect(speed.getByRole("button", { name: "Standard" })).toHaveAttribute("aria-pressed", "true");
  const chipSpeed = page.locator("[data-model-chip-speed]");
  await expect(chipSpeed).toHaveCount(0);
  await speed.getByRole("button", { name: "Fast" }).click();
  await expect(chipSpeed).toHaveAttribute("data-model-chip-speed", "fast");
  await speed.getByRole("button", { name: "Standard" }).click();
  await expect(chipSpeed).toHaveCount(0);
  await speed.getByRole("button", { name: "Fast" }).click();
  await page.keyboard.press("Escape");
  await page.getByRole("textbox", { name: "Message" }).fill("hello");
  await page.keyboard.press("Enter");
  await expect.poll(() => sent(page, "start_thread")).toEqual([expect.objectContaining({
    modelSelection: { instanceId: "cursor", model: "composer-2", options: [{ id: "fastMode", value: true }] } })]);
});

test("composer: Fast shown off goes out as off, also when the speed row was never touched", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.getByRole("button", { name: "New thread" }).first().click();
  await page.getByRole("button", { name: "New thread model: gpt-6.1-sol" }).click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  await picker.getByRole("button", { name: "Cursor", exact: true }).click();
  await picker.getByRole("button", { name: "Composer 2", exact: true }).click();
  await page.keyboard.press("Escape");
  await page.getByRole("textbox", { name: "Message" }).fill("hello");
  await page.keyboard.press("Enter");
  await expect.poll(() => sent(page, "start_thread")).toEqual([expect.objectContaining({
    modelSelection: { instanceId: "cursor", model: "composer-2", options: [{ id: "fastMode", value: false }] } })]);
});

test("new thread: effort and speed picked in the panel go out with start_thread", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.getByRole("button", { name: "New thread" }).first().click();
  await page.getByRole("button", { name: "New thread model: gpt-6.1-sol" }).click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  await picker.getByRole("slider", { name: "Effort" }).focus();
  await page.keyboard.press("ArrowDown");
  await picker.getByRole("group", { name: "Speed" }).getByRole("button", { name: "Ultrafast" }).click();
  await expect(page.getByRole("button", { name: "New thread model: gpt-6.1-sol" })).toHaveText("6.1 Sol · Medium");
  await expect(page.locator("[data-model-chip-speed]")).toHaveAttribute("data-model-chip-speed", "ultrafast");
  await page.keyboard.press("Escape");
  await page.getByRole("textbox", { name: "Message" }).fill("hello");
  await page.keyboard.press("Enter");
  await expect.poll(() => sent(page, "start_thread")).toEqual([expect.objectContaining({
    modelSelection: { instanceId: "codex", model: "gpt-6.1-sol", options: [{ id: "reasoningEffort", value: "medium" }, { id: "serviceTier", value: "ultrafast" }] } })]);
});

test("new thread: starts on the Codex catalog's default model with its effort control, never an unlisted slug (gap G14)", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  // This account's Codex catalog does not list gpt-6.1-sol; its default is GPT-6.1 Terra.
  await page.evaluate(() => {
    const fp = (window as unknown as { __goat2FakeProviders: { entries: Array<{ instanceId: string; probe: { models: Array<{ slug: string; isDefault?: boolean }> } }>; changed: () => void } }).__goat2FakeProviders;
    for (const e of fp.entries.filter((x) => x.instanceId.startsWith("codex"))) {
      e.probe.models = e.probe.models.filter((m) => m.slug !== "gpt-6.1-sol").map((m) => ({ ...m, isDefault: m.slug === "gpt-6.1-terra" }));
    }
    fp.changed();
  });
  await page.getByRole("button", { name: "New thread", exact: true }).first().click();
  await expect(page.getByRole("button", { name: "New thread model: gpt-6.1-terra" })).toHaveText("6.1 Terra · High");
  await page.getByRole("textbox", { name: "Message" }).fill("hello");
  await page.keyboard.press("Enter");
  await expect.poll(() => sent(page, "start_thread")).toEqual([expect.objectContaining({ modelSelection: { instanceId: "codex", model: "gpt-6.1-terra" } })]);
});

test("new thread: with no enabled provider that reports a model it says so and starts nothing", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.evaluate(() => {
    const fp = (window as unknown as { __goat2FakeProviders: { entries: Array<{ probe: { models: unknown[] } }>; changed: () => void } }).__goat2FakeProviders;
    for (const e of fp.entries) e.probe.models = [];
    fp.changed();
  });
  await page.getByRole("button", { name: "New thread", exact: true }).first().click();
  await page.getByRole("textbox", { name: "Message" }).fill("hello");
  await page.keyboard.press("Enter");
  await expect(page.getByText("No provider has a model to run. Turn one on or add one in Settings > Providers.")).toBeVisible();
  expect(await sent(page, "start_thread")).toEqual([]);
});

test("new thread: a picked model whose provider was turned off since is refused with the reason, nothing starts", async ({ page }) => {
  await page.goto("/?fake=1NEM-1");
  await page.getByRole("button", { name: "New thread", exact: true }).first().click();
  await page.getByRole("button", { name: "New thread model: gpt-6.1-sol" }).click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  await picker.getByRole("button", { name: "Cursor", exact: true }).click();
  await picker.getByRole("button", { name: "Composer 2", exact: true }).click();
  await page.evaluate(() => {
    const fp = (window as unknown as { __goat2FakeProviders: { entries: Array<{ instanceId: string; enabled: boolean }>; changed: () => void } }).__goat2FakeProviders;
    fp.entries.find((e) => e.instanceId === "cursor")!.enabled = false;
    fp.changed();
  });
  await page.getByRole("textbox", { name: "Message" }).fill("hello");
  await page.keyboard.press("Enter");
  await expect(page.getByText("composer-2 is not available from Cursor any more. Pick another model.")).toBeVisible();
  expect(await sent(page, "start_thread")).toEqual([]);
});

test("new bot: created on the Codex catalog's default model; with no usable model it says so and creates nothing (gap G14)", async ({ page }) => {
  await page.goto("/?fake=2PU-1");
  const setModels = (keep: "terra" | "none") => page.evaluate((k) => {
    const fp = (window as unknown as { __goat2FakeProviders: { entries: Array<{ instanceId: string; probe: { models: Array<{ slug: string; isDefault?: boolean }> } }>; changed: () => void } }).__goat2FakeProviders;
    for (const e of fp.entries) {
      e.probe.models = k === "none" ? [] : e.instanceId.startsWith("codex")
        ? e.probe.models.filter((m) => m.slug !== "gpt-6.1-sol").map((m) => ({ ...m, isDefault: m.slug === "gpt-6.1-terra" })) : e.probe.models;
    }
    fp.changed();
  }, keep);
  await setModels("none");
  await page.getByLabel("Name", { exact: true }).fill("Triage");
  await page.getByLabel("Create bot").click();
  await expect(page.getByText("No provider has a model to run. Turn one on or add one in Settings > Providers.")).toBeVisible();
  expect(await sent(page, "create_bot")).toEqual([]);
  await page.reload();
  await setModels("terra");
  await page.getByLabel("Name", { exact: true }).fill("Triage");
  await page.getByLabel("Create bot").click();
  await expect.poll(() => sent(page, "create_bot")).toEqual([expect.objectContaining({ modelSelection: { instanceId: "codex", model: "gpt-6.1-terra" } })]);
});

test("a started thread: a red-dot provider still opens its sign-in; its models stay locked (owner 2026-11-30)", async ({ page }) => {
  await page.goto("/?fake=2R-1");
  await dismissDock(page);
  await page.getByRole("button", { name: /^Reviewer model:/ }).click();
  const picker = page.getByRole("dialog", { name: "Choose a model" });
  await picker.getByRole("button", { name: "Claude (needs you)" }).click();
  await expect(picker.locator("[data-needs-you-copy]")).toHaveText("Sign in to Claude to use these models.");
  await expect(picker.getByRole("button", { name: "Claude Opus 5.5", exact: true })).toBeDisabled();
  await picker.getByRole("group", { name: "Claude" }).getByRole("button", { name: "Sign in", exact: true }).click();
  await expect.poll(() => sent(page, "provider_auth_start")).toEqual([expect.objectContaining({ instanceId: "claudeAgent" })]);
  expect(await sent(page, "change_thread")).toEqual([]);
});
