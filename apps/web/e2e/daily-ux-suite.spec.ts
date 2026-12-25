// The daily web and desktop UX suite in a real browser, light and dark (docs/design/devlog/2026-12-25-daily-ux-suite.md).
// UX_SHOT_DIR=<folder> also saves the captures.
import { expect, test, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";

type Card = Record<string, unknown> & { id: string };
interface Fake {
  world: { bots: Array<Record<string, unknown> & { botId: string }>; threads: Record<string, { card: Card; lines: unknown[] }> };
  globalSkills: unknown[];
  cardSubs: Set<string>;
  threadSubs: Map<string, string>;
  emit(frame: unknown): void;
  command(frame: { type: string; reqId: string }): void;
}
type FakeWindow = { __goat2Fake: Fake };

async function shot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  if (!dir) return;
  mkdirSync(dir, { recursive: true });
  await page.screenshot({ path: `${dir}/${name}.png` });
}

/** Opens a scene whose demo host has skills, a one-time routine that is over and a bot with open and closed chats. */
async function open(page: Page, scene: string, scheme: "light" | "dark") {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
  await page.addInitScript(() => {
    let fake: Fake;
    Object.defineProperty(window, "__goat2Fake", {
      configurable: true,
      get: () => fake,
      set: (next: Fake) => {
        fake = next;
        const skill = (name: string, displayName: string, description: string) => ({ name, displayName, description, path: "/demo/.goat/skills/" + name + "/SKILL.md", enabled: true, source: "goat", slug: name, userInvocable: true });
        fake.globalSkills = [
          skill("code-review", "Code review", "Reviews a change before it lands"),
          skill("release-notes", "Release notes", "Writes notes from merged changes"),
          skill("triage", "Triage", "Sorts new issues"),
          skill("translate", "Translate", "Checks every language"),
        ];
        const bot = fake.world.bots.find((b) => b.botId === "reviewer")!;
        const session = fake.world.threads["t-reviewer"]!;
        const chats: Array<[string, string, string | null]> = [
          ["chat-release", "Release 2.4", null], ["chat-budget", "Budget review", null],
          ["old-hiring", "Hiring plan", "2026-11-27T09:00:00Z"], ["old-pricing", "Pricing questions", "2026-11-26T15:30:00Z"], ["old-onboarding", "Onboarding copy", "2026-11-20T11:00:00Z"],
        ];
        for (const [id, title] of chats) fake.world.threads[id] = { card: { ...session.card, id, title }, lines: [] };
        bot.chatTabs = chats.map(([threadId, , closedAt]) => (closedAt ? { threadId, closedAt } : { threadId }));
        const command = fake.command.bind(fake);
        const run = { firingId: "f", runId: "r", threadId: "t", status: "succeeded", dispatchStatus: "dispatched", requestedAt: "2026-11-26T09:00:00Z", dispatchedAt: "2026-11-26T09:00:01Z", completedAt: "2026-11-26T09:01:00Z", error: null };
        const task = (id: string, title: string, patch: object) => ({
          routineMode: null, scheduledTaskId: id, title, prompt: "p", enabled: true, projectId: null, boundThreadId: "t-reviewer", freshSession: false, schedule: { type: "fixed_time", timeOfDay: "09:00", weekdays: [] }, notificationPolicy: "important_updates",
          nextRunAt: null, lastRunStatus: "succeeded", lastRun: run, recentRuns: [], recentRunsIncomplete: false, lastRunError: null, runCount: 4, lastRunAt: "2026-11-26T09:01:00Z", webhookUrl: null, webhookUrlUnavailableReason: null, webhookSignature: null, webhookSignatureSecretRef: null, ...patch,
        });
        fake.command = (frame) => frame.type === "list_scheduled_tasks"
          ? fake.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { timeZone: "UTC", scheduledTasks: [
              task("daily", "Morning triage", {}),
              task("once", "Remind me about the launch", { enabled: false, runCount: 1, expiresAt: "2026-11-26T12:00:00Z" }),
            ] } })
          : command(frame);
      },
    });
  });
  await page.goto("/?fake=" + scene);
  await expect.poll(() => page.evaluate(() => document.documentElement.classList.contains("dark"))).toBe(scheme === "dark");
  // The scene's own screen, past its loading placeholders.
  await expect(scene === "2R-1" ? page.locator("[data-routines-count]") : page.getByLabel("Message", { exact: true })).toBeVisible({ timeout: 30_000 });
}

const TABLE = "Here is the comparison.\n\n| Region | Requests | p50 | p95 | Error rate | Owner | Notes |\n| --- | --- | --- | --- | --- | --- | --- |\n"
  + ["Frankfurt", "Seoul", "Virginia", "Sydney"].map((r, i) => `| ${r} | ${(i + 2) * 1204} | ${40 + i * 7} ms | ${180 + i * 22} ms | 0.${i + 1}% | Platform | Rolled out on day ${i + 1}, watched for a full week |`).join("\n") + "\n";

const append = (page: Page, threadId: string, text: string) => page.evaluate(([id, t]) => {
  const fake = (window as unknown as FakeWindow).__goat2Fake;
  const subId = [...fake.threadSubs].find(([, thread]) => thread === id)![0];
  fake.emit({ type: "text_append", subId, threadId: id, itemId: "it-table", offset: 0, text: t });
}, [threadId, text] as const);
const threadOpen = (page: Page, threadId: string) => expect.poll(() => page.evaluate((id) => [...((window as unknown as Partial<FakeWindow>).__goat2Fake?.threadSubs.values() ?? [])].includes(id), threadId)).toBe(true);

for (const scheme of ["light", "dark"] as const) {
  test.describe(scheme, () => {
    test("a bot's tabs take a colour, and a closed chat is found and reopened", async ({ page }) => {
      await open(page, "2R-1", scheme);
      const tab = page.locator('[data-bot-chat-tab="chat-release"]');
      for (const [id, color] of [["chat-release", "green"], ["chat-budget", "purple"]] as const) {
        await page.locator(`[data-bot-chat-tab="${id}"]`).click({ button: "right" });
        await page.locator(`[data-tab-color="${color}"]`).click();
        await expect(page.locator("[data-bot-tab-menu]")).toHaveCount(0);
      }
      await expect(tab.locator('[data-color="green"]')).toBeVisible();
      await tab.click({ button: "right" });
      await expect(page.locator("[data-bot-tab-menu] [data-tab-color]")).toHaveCount(9);
      await expect(page.locator('[data-tab-color="green"]')).toHaveAttribute("aria-checked", "true");
      await shot(page, "tab-menu-" + scheme);
      await page.keyboard.press("Escape");
      await page.reload();
      await expect(tab.locator('[data-color="green"]')).toBeVisible();

      await page.locator("[data-bot-chat-closed]").click();
      await expect(page.locator("[data-closed-chat]")).toHaveCount(3);
      await shot(page, "closed-chats-" + scheme);
      await page.keyboard.type("pricing");
      await expect(page.locator("[data-closed-chat]")).toHaveCount(1);
      await page.keyboard.press("Enter");
      await expect(page.locator('[data-bot-chat-tab="old-pricing"]')).toHaveAttribute("aria-selected", "true");
      await expect(page.locator("[data-closed-chats]")).toHaveCount(0);
    });

    test("skills pinned from the menu insert from the footer", async ({ page }) => {
      await open(page, "1NEM-1", scheme);
      const input = page.getByLabel("Message", { exact: true });
      await input.click();
      await page.keyboard.type("$");
      const row = (name: string) => page.locator(`[data-composer-item-id="skill:global:${name}"], [data-composer-item-id$=":${name}"]`).first();
      await expect(row("code-review")).toBeVisible();
      await row("code-review").hover();
      await row("code-review").locator("[data-skill-pin]").click();
      await row("triage").hover();
      await row("triage").locator("[data-skill-pin]").click();
      await expect(input).toBeFocused();
      await expect(page.locator('[data-composer-trigger-group="Pinned"]')).toBeVisible();
      await shot(page, "skill-pins-menu-" + scheme);
      await page.keyboard.press("Backspace");
      const chips = page.locator("[data-pinned-skill]");
      await expect(chips).toHaveCount(2);
      const chip = page.locator('[data-pinned-skill="code-review"]');
      await chip.click();
      await expect(input.locator('[data-composer-skill-chip="true"]')).toHaveCount(1);
      await chip.click();
      await expect(input.locator('[data-composer-skill-chip="true"]')).toHaveCount(1);
      await shot(page, "skill-pins-footer-" + scheme);
    });

    test("a table opens on the whole window and closes three ways", async ({ page }) => {
      await open(page, "2R-1", scheme);
      await threadOpen(page, "t-reviewer");
      await append(page, "t-reviewer", TABLE);
      const expand = page.locator("[data-table-expand]").last();
      const box = page.locator("[data-table-lightbox]");
      await expand.click();
      await expect(box.locator("tbody tr")).toHaveCount(4);
      await shot(page, "table-lightbox-" + scheme);
      await page.keyboard.press("Escape");
      await expect(box).toHaveCount(0);
      await expect(expand).toBeFocused();
      await expand.click();
      await expect(box).toBeVisible();
      await page.mouse.click(4, 4);
      await expect(box).toHaveCount(0);
      await expand.click();
      await box.getByRole("button", { name: "Close" }).click();
      await expect(box).toHaveCount(0);
    });

    test("a whole chat exports as a file", async ({ page }) => {
      await open(page, "2R-1", scheme);
      await page.locator('[data-bot-chat-tab="t-reviewer"]').click({ button: "right" });
      await page.locator("[data-tab-action=export]").click();
      const save = page.locator("[data-export-download]");
      await expect(save).toBeEnabled();
      await shot(page, "chat-export-" + scheme);
      const [file] = await Promise.all([page.waitForEvent("download"), save.click()]);
      expect(file.suggestedFilename()).toMatch(/\.md$/);
    });

    test("a completed one-time routine folds away", async ({ page }) => {
      await open(page, "2R-1", scheme);
      const fold = page.locator("[data-routines-completed]");
      await expect(fold).toHaveText("Completed (1)");
      await expect(page.locator("[data-routine-row]")).toHaveCount(1);
      await shot(page, "routines-folded-" + scheme);
      await fold.click();
      await expect(page.locator('[data-routines-completed-list] [data-routine-row="once"]')).toBeVisible();
      await shot(page, "routines-open-" + scheme);
    });

    test("ten alerts in a minute offer a mute that can be undone", async ({ page, context }) => {
      await context.grantPermissions(["notifications"]);
      await open(page, "2R-1", scheme);
      await threadOpen(page, "t-reviewer");
      const send = (patch: object, from = 0) => page.evaluate(([p, start]) => {
        const fake = (window as unknown as FakeWindow).__goat2Fake;
        for (let i = start; i < 10; i++) {
          const id = "t-burst-" + i;
          const card = { ...fake.world.threads["t-reviewer"]!.card, id, kind: "worker", botId: null, title: "Check " + i, status: "idle", parent: { threadId: "t-reviewer" }, ...p };
          fake.world.threads[id] = { card, lines: [] };
          for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, cardSeq: 90_000 + i + ("needsYou" in p ? 100 : 0), card: { ...card, cardSeq: 90_000 + i + ("needsYou" in p ? 100 : 0) } });
        }
      }, [patch, from] as const);
      await send({});
      await expect(page.locator("[data-alert-burst]")).toHaveCount(0);
      await send({ status: "needs_you", openAsks: 1, needsYouAt: "2026-11-28T12:00:00Z", needsYou: { kind: "approval", summary: "Run the check?" } });
      const banner = page.locator("[data-alert-burst]");
      await expect(banner).toHaveAttribute("data-alert-burst", "offer");
      await shot(page, "alert-mute-offer-" + scheme);
      await page.locator("[data-alert-mute]").click();
      await expect(banner).toHaveAttribute("data-alert-burst", "muted");
      await shot(page, "alert-muted-" + scheme);
      await page.locator("[data-alert-unmute]").click();
      await expect(banner).toHaveCount(0);
    });

    test("a URL in the terminal says where it leads and asks the network for nothing", async ({ page }) => {
      const requests: string[] = [];
      page.on("request", (request) => requests.push(request.url()));
      await page.addInitScript(() => {
        const drawn: string[] = [];
        (window as unknown as { __drawn: string[] }).__drawn = drawn;
        const fill = CanvasRenderingContext2D.prototype.fillText;
        CanvasRenderingContext2D.prototype.fillText = function (...args) { drawn.push(args[0]); fill.apply(this, args); };
      });
      const drawn = (text: string) => expect.poll(() => page.evaluate((t) => (window as unknown as { __drawn: string[] }).__drawn.some((line) => line.includes(t)), text), { timeout: 20_000 }).toBe(true);
      await open(page, "1NEM-1", scheme);
      await page.getByTestId("sidebar-settled-shelf-toggle").click();
      await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
      await page.keyboard.press("ControlOrMeta+j");
      const drawer = page.locator("[data-thread-terminal-drawer]:visible");
      await drawn("GOAT demo terminal");
      await drawer.locator('textarea[aria-label="Terminal input"]').focus();
      await page.keyboard.type("https://docs.example.com/guide/start?from=terminal");
      await page.keyboard.press("Enter");
      await drawn("docs.example.com");
      const canvas = (await drawer.locator("canvas").first().boundingBox())!;
      const card = page.locator("[data-terminal-url-card]");
      // The echoed line's row is not known here, so the pointer goes down the rows until the card shows.
      await expect.poll(async () => {
        for (let y = 8; y < Math.min(canvas.height, 200); y += 8) {
          await page.mouse.move(canvas.x + 90, canvas.y + y);
          if (await card.waitFor({ state: "visible", timeout: 400 }).then(() => true, () => false)) return true;
        }
        return false;
      }, { timeout: 30_000 }).toBe(true);
      await expect(card).toContainText("docs.example.com");
      await expect(card).toContainText("Click to open");
      await shot(page, "terminal-url-card-" + scheme);
      await page.mouse.move(4, 4);
      await expect(card).toHaveCount(0);
      expect(requests.filter((url) => url.includes("example.com"))).toEqual([]);
    });
  });
}
