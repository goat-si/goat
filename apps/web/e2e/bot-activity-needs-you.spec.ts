// #7221: the bot's Activity counts filter its lists, and a "Needs you" task is answered inside the side panel. The demo
// host gets three waiting workers of Reviewer: a question, an approval and a request the thread does not hold.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { mkdirSync } from "node:fs";

async function saveShot(page: Page, name: string) {
  const dir = process.env.UX_SHOT_DIR;
  if (!dir) return;
  mkdirSync(dir, { recursive: true });
  await page.screenshot({ path: dir + "/" + name + ".png" });
}

async function openBot(page: Page, scheme: "light" | "dark") {
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
  await page.goto("/?fake=2R-1");
  // The first page of a run waits for the dev server to compile the app.
  await expect(page.locator("[data-task]").first()).toBeVisible({ timeout: 40_000 });
  await expect.poll(() => page.evaluate(() => document.documentElement.classList.contains("dark"))).toBe(scheme === "dark");
  await page.evaluate(() => {
    type Thread = { card: Record<string, unknown>; lines: unknown[] };
    const fake = (window as unknown as { __goat2Fake: { world: { threads: Record<string, Thread> }; touch(t: Thread, patch: Record<string, unknown>): void } }).__goat2Fake;
    const at = String(fake.world.threads["t-fix-empty"]!.card.updatedAt);
    const add = (id: string, title: string, goal: string, kind: string, summary: string, ask: Record<string, unknown> | null) => {
      const run = "run-" + id;
      const events: Record<string, unknown>[] = [
        { type: "input.accepted", inputId: "in-" + id, from: { kind: "agent", threadId: "t-reviewer" }, mode: "followup", text: goal, clientRequestId: "cr-" + id },
        { type: "run.started", runId: run, inputIds: ["in-" + id], generation: 1, engineRef: null },
      ];
      if (ask) {
        events.push({ type: "item.completed", runId: run, engineLocator: null, item: { id: "ask-" + id, threadId: id, runId: run, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: 1, status: "waiting", title: null, startedAt: at, completedAt: at, updatedAt: at, requestId: "req-" + id, ...ask } });
        events.push({ type: "request.opened", requestId: "req-" + id, runId: run, itemId: "ask-" + id, kind, summary });
      }
      const thread: Thread = {
        card: { ...fake.world.threads["t-fix-empty"]!.card, id, title, status: "needs_you", needsYou: { kind, summary }, activeRunId: run, activeRunStartedAt: at },
        lines: events.map((event, index) => ({ v: 1, seq: index + 1, at, ...event })),
      };
      fake.world.threads[id] = thread;
      fake.touch(thread, {});
    };
    add("t-ask-region", "Roll out the model list fix", "Release the model list fix once the checks pass.", "question", "Which environment should get the fix first?", {
      type: "user_input_request",
      questions: [{ id: "env", header: "Environment", question: "Which environment should get the fix first?", options: [{ label: "Staging", description: "Verify it there, then promote it" }, { label: "Production", description: "Release it to everyone now" }] }],
    });
    add("t-ask-tests", "Check the release build", "Build the release and run the full suite.", "approval", "Run the full browser suite?", {
      type: "approval_request", requestKind: "command", prompt: "pnpm test:browser", reason: "Runs every browser test (about 12 minutes).",
      options: [{ decision: "cancel", label: "Cancel" }, { decision: "decline", label: "Decline" }, { decision: "acceptForSession", label: "Always allow this session" }, { decision: "accept", label: "Approve" }],
    });
    add("t-ask-lost", "Update the changelog", "Write the changelog for the next release.", "question", "Which version number should the entry use?", null);
  });
  await expect(page.locator('[data-task="t-ask-region"]')).toBeVisible();
}

const bucket = (page: Page, id: string) => page.locator('button[data-bot-activity-bucket="' + id + '"]');
const task = (page: Page, id: string) => page.locator('[data-task="' + id + '"]');

/** WCAG contrast of an element's text against the first opaque background behind it. */
async function contrast(target: Locator) {
  return target.evaluate((el) => {
    const canvas = document.createElement("canvas").getContext("2d", { willReadFrequently: true })!;
    const rgba = (css: string) => { canvas.clearRect(0, 0, 1, 1); canvas.fillStyle = css; canvas.fillRect(0, 0, 1, 1); return [...canvas.getImageData(0, 0, 1, 1).data]; };
    const luminance = ([r, g, b]: number[]) => {
      const f = (v: number) => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; };
      return 0.2126 * f(r!) + 0.7152 * f(g!) + 0.0722 * f(b!);
    };
    let node: Element | null = el;
    let back = rgba(getComputedStyle(el).backgroundColor);
    while (node && back[3]! < 255) { node = node.parentElement; if (node) back = rgba(getComputedStyle(node).backgroundColor); }
    const a = luminance(rgba(getComputedStyle(el).color)), b = luminance(back);
    return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
  });
}

for (const scheme of ["light", "dark"] as const) {
  test("Activity counts filter the lists (" + scheme + ")", async ({ page }) => {
    await openBot(page, scheme);
    await saveShot(page, "activity-all-" + scheme);
    const rows = page.locator("[data-task]");
    const all = await rows.count();

    await expect(bucket(page, "needs_you")).toHaveText("Needs you3");
    // Nothing came from Slack, so there is no count for it.
    await expect(bucket(page, "slack")).toHaveCount(0);
    for (const id of ["needs_you", "running", "done"]) expect(await contrast(bucket(page, id))).toBeGreaterThanOrEqual(4.5);
    expect((await bucket(page, "needs_you").boundingBox())!.height).toBeGreaterThanOrEqual(24);

    await bucket(page, "needs_you").click();
    await expect(bucket(page, "needs_you")).toHaveAttribute("aria-pressed", "true");
    await expect(rows).toHaveCount(3);
    expect(await contrast(bucket(page, "needs_you"))).toBeGreaterThanOrEqual(4.5);
    await page.mouse.move(10, 10);
    await saveShot(page, "activity-filtered-" + scheme);

    // Opening a task and coming back keeps the filter, so the waiting tasks can be worked through one by one.
    await task(page, "t-ask-tests").click();
    await page.locator("[data-worker-frame]").getByRole("button", { name: "Back to Overview" }).click();
    await expect(bucket(page, "needs_you")).toHaveAttribute("aria-pressed", "true");
    await expect(rows).toHaveCount(3);

    // Keyboard, and the way back.
    await bucket(page, "needs_you").focus();
    await page.keyboard.press("Space");
    await expect(bucket(page, "needs_you")).toHaveAttribute("aria-pressed", "false");
    await expect(rows).toHaveCount(all);
  });

  test("a waiting task is answered in the panel (" + scheme + ")", async ({ page }) => {
    await openBot(page, scheme);
    const panel = page.locator("[data-worker-frame]");
    const answer = panel.locator("[data-worker-answer]");

    await task(page, "t-ask-region").click();
    await expect(panel).toBeVisible();
    await expect(panel).toContainText("Which environment should get the fix first?");
    await saveShot(page, "worker-question-" + scheme);
    const staging = answer.getByRole("button", { name: /Staging/ });
    await expect(staging).toBeVisible();
    expect(await panel.evaluate((el) => el.scrollWidth <= el.clientWidth && [...el.querySelectorAll("button")].every((b) => b.getBoundingClientRect().right <= el.getBoundingClientRect().right))).toBe(true);

    // A half-typed answer is still there after Back.
    const editor = answer.locator('[data-testid="composer-editor"]');
    await editor.click();
    await page.keyboard.type("The canary first");
    await panel.getByRole("button", { name: "Back to Overview" }).click();
    await task(page, "t-ask-region").click();
    await expect(editor).toHaveText("The canary first");
    await answer.getByRole("button", { name: "Submit answer" }).click();
    await expect(answer).toHaveCount(0);
    expect(await page.evaluate(() => (window as unknown as { __goat2FakeAnswers?: unknown }).__goat2FakeAnswers)).toEqual({ env: "The canary first" });

    await panel.getByRole("button", { name: "Back to Overview" }).click();
    await expect(bucket(page, "needs_you")).toHaveText("Needs you2");
    await task(page, "t-ask-tests").click();
    await expect(panel).toContainText("Check the release build");
    await saveShot(page, "worker-approval-" + scheme);
    await answer.getByRole("button", { name: "Approve", exact: true }).click();
    await expect(answer).toHaveCount(0);
    await panel.getByRole("button", { name: "Back to Overview" }).click();

    // The thread holds no request: the panel says where to answer.
    await task(page, "t-ask-lost").click();
    await expect(panel).toContainText("Which version number should the entry use?");
    await saveShot(page, "worker-fallback-" + scheme);
    await answer.getByRole("button", { name: "Answer in thread" }).click();
    await expect(panel).toHaveCount(0);
  });
}

test("a long request stays reachable in the shortest window", async ({ page }) => {
  await openBot(page, "light");
  await page.setViewportSize({ width: 1280, height: 620 });
  await page.evaluate(() => {
    type Item = { type: string; prompt?: string; reason?: string; questions?: { question: string; multiSelect?: boolean; options: { label: string; description: string }[] }[] };
    const { threads } = (window as unknown as { __goat2Fake: { world: { threads: Record<string, { lines: { item?: Item }[] }> } } }).__goat2Fake.world;
    const ask = (id: string) => threads[id]!.lines.find((line) => line.item)!.item!;
    const question = ask("t-ask-region").questions![0]!;
    question.multiSelect = true;
    question.question = "Which environments should get the fix first? ".repeat(6);
    question.options = Array.from({ length: 8 }, (_, index) => ({ label: "Region " + (index + 1), description: "Release it there and watch the error rate for an hour" }));
    ask("t-ask-tests").prompt = "pnpm test:browser --shard one-of-a-very-long-list ".repeat(12);
    ask("t-ask-tests").reason = "Runs every browser test against the release build. ".repeat(8);
  });
  const panel = page.locator("[data-worker-frame]");
  const reachable = async (button: Locator) => {
    await button.scrollIntoViewIfNeeded();
    await expect(button).toBeInViewport({ ratio: 1 });
    expect(await button.evaluate((el) => { const r = el.getBoundingClientRect(); const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2); return hit === el || el.contains(hit); })).toBe(true);
  };
  await task(page, "t-ask-region").click();
  await panel.getByRole("checkbox", { name: /Region 8/ }).or(panel.getByRole("button", { name: /Region 8/ })).first().click();
  await reachable(panel.getByRole("button", { name: "Submit answer" }));
  await panel.getByRole("button", { name: "Back to Overview" }).click();
  await task(page, "t-ask-tests").click();
  await reachable(panel.getByRole("button", { name: "Approve", exact: true }));
});

test("the next-question shortcut reaches a request in the panel", async ({ page }) => {
  await openBot(page, "light");
  await task(page, "t-ask-region").click();
  const drawer = page.locator('[data-worker-answer] [data-chat-composer-top-drawer="true"]');
  await expect(drawer).toBeVisible();
  for (let i = 0; i < 2 && (await drawer.locator(":focus").count()) === 0; i++) await page.keyboard.press("ControlOrMeta+Shift+u");
  await expect(drawer.locator(":focus")).toHaveCount(1);
});

test("answering by keyboard keeps focus in the panel", async ({ page }) => {
  await openBot(page, "light");
  await task(page, "t-ask-tests").click();
  const panel = page.locator("[data-worker-frame]");
  await panel.getByRole("button", { name: "Approve", exact: true }).focus();
  await page.keyboard.press("Enter");
  await expect(panel.locator("[data-worker-answer]")).toHaveCount(0);
  await expect(panel.locator("[data-panel-title]")).toBeFocused();
});

for (const scheme of ["light", "dark"] as const) {
  test("general bot work keeps the answer buttons' own look (" + scheme + ")", async ({ page }) => {
    await openBot(page, scheme);
    const look = async () => {
      const approve = page.locator("[data-worker-answer]").getByRole("button", { name: "Approve", exact: true });
      await expect(approve).toBeVisible();
      return approve.evaluate((el) => { const s = getComputedStyle(el); return [s.backgroundColor, s.color, s.borderRadius, s.fontSize, s.fontWeight]; });
    };
    await task(page, "t-ask-tests").click();
    const coding = await look();
    await page.locator("[data-worker-frame]").getByRole("button", { name: "Back to Overview" }).click();
    await page.evaluate(() => {
      const fake = (window as unknown as { __goat2Fake: { world: { threads: Record<string, unknown> }; touch(t: unknown, patch: Record<string, unknown>): void } }).__goat2Fake;
      fake.touch(fake.world.threads["t-ask-tests"], { botWorkKind: "general" });
    });
    await task(page, "t-ask-tests").click();
    await expect(page.locator(".gw-track")).toBeVisible();
    expect(await look()).toEqual(coding);
    await saveShot(page, "worker-general-" + scheme);
  });
}
