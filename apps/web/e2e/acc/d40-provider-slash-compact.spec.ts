import { expect, test } from "@playwright/test";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import {
  addProjectViaUi,
  composerTextbox,
  createGitProject,
  openThreadsMode,
  saveFailureArtifacts,
  selectModelAndEffort,
  sendComposerMessage,
  startRealHost,
  waitForRunToFinish,
  waitForTimelineText,
  type ManagedHost,
} from "./harness";

test.setTimeout(300_000);

async function readProvidersFromWire(host: ManagedHost) {
  const u = new URL(host.wsUrl);
  const resp = await fetch(`http://${u.host}/auth/ws-ticket`, {
    method: "POST",
    headers: { Authorization: `Bearer ${host.token}` },
  });
  if (!resp.ok) throw new Error(`ws-ticket failed: ${resp.status}`);
  const { ticket } = (await resp.json()) as { ticket?: string };
  u.searchParams.delete("token");
  u.searchParams.set("ticket", ticket!);

  const ws = new WebSocket(u.toString());
  try {
    await new Promise<void>((resolve, reject) => {
      const t = setTimeout(() => reject(new Error("WS open timeout")), 15_000);
      ws.addEventListener("open", () => {
        clearTimeout(t);
        resolve();
      });
      ws.addEventListener("error", () => {
        clearTimeout(t);
        reject(new Error("WS open error"));
      });
    });
    const providers = await new Promise<
      Array<{
        instanceId: string;
        driver: string;
        probe?: { slashCommands?: Array<{ name: string }> };
      }>
    >((resolve, reject) => {
      const t = setTimeout(() => reject(new Error("subscribe_providers timeout")), 15_000);
      ws.addEventListener("message", (ev) => {
        try {
          const f = JSON.parse(String(ev.data)) as {
            type?: string;
            subId?: string;
            providers?: Array<{
              instanceId: string;
              driver: string;
              probe?: { slashCommands?: Array<{ name: string }> };
            }>;
          };
          if (f.type === "providers" && f.subId === "d40-prov") {
            clearTimeout(t);
            resolve(f.providers ?? []);
          }
        } catch {
          /* ignore */
        }
      });
      ws.send(JSON.stringify({ type: "subscribe_providers", subId: "d40-prov" }));
    });
    return providers;
  } finally {
    try {
      ws.close();
    } catch {
      /* ignore */
    }
  }
}

test("D40 Codex /compact and provider slash commands: menu scoping, real compaction + context retention, empty & running guards", async ({
  page,
}) => {
  let host: ManagedHost | null = null;
  const diag: Record<string, unknown> = {};
  const steps: Record<string, string> = {};

  try {
    const project = createGitProject("D40-repo");
    host = await startRealHost("D40");
    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");

    // --- Part 1: Provider wire capability scoping (Codex has /compact; non-Codex engines without it do not) ---
    const providers = await readProvidersFromWire(host);
    const providerSlashMap = Object.fromEntries(
      providers.map((p) => [p.instanceId, (p.probe?.slashCommands ?? []).map((c) => c.name)]),
    );
    diag.providerSlashMap = providerSlashMap;
    expect(providerSlashMap.codex ?? []).toContain("compact");
    for (const id of ["antigravity", "fx", "grok", "omo", "pi"]) {
      if (id in providerSlashMap) {
        expect(providerSlashMap[id]).not.toContain("compact");
      }
    }
    steps.engineCapabilityScoping = "PASS";

    // --- Part 2: Empty / new thread: slash menu does NOT offer /compact; typing /compact directly is refused or visibly answered (not silently dropped) ---
    const box = composerTextbox(page);
    await box.click();
    await box.fill("/");
    await page.waitForTimeout(500);
    const emptyMenuItems = await page
      .locator('[role="listbox"] [role="option"], [role="menu"] [role="menuitem"], [data-composer-menu] button')
      .allInnerTexts()
      .catch(() => [] as string[]);
    diag.emptyThreadSlashMenu = emptyMenuItems;
    expect(emptyMenuItems.some((t) => /\/compact\b/i.test(t))).toBe(false);

    // Try sending /compact directly on an empty/new thread and observe what happens (must not silently drop!).
    await box.fill("/compact");
    await box.press("Enter");
    await page.waitForTimeout(4_000);
    const emptyAlerts = await page.locator('[role="alert"], [data-outbox]').allInnerTexts().catch(() => []);
    const emptyTimeline = (await page.locator("[data-timeline]").first().innerText().catch(() => "")).trim();
    const emptyThreadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline").catch(() => null);
    let emptyLogTail: string[] = [];
    if (emptyThreadId) {
      await waitForRunToFinish(page, 60_000).catch(() => {});
      const p = join(host.dataDir, "threads", emptyThreadId, "goat.jsonl");
      if (existsSync(p)) {
        emptyLogTail = readFileSync(p, "utf8").trim().split(/\r?\n/).slice(-10);
      }
    }
    const emptyTimelineAfter = (await page.locator("[data-timeline]").first().innerText().catch(() => "")).trim();
    const emptyBoxAfter = (await box.innerText().catch(() => "")).trim();
    diag.emptyThreadCompactSubmit = {
      alerts: emptyAlerts,
      threadId: emptyThreadId,
      timelineBefore: emptyTimeline.slice(0, 300),
      timelineAfter: emptyTimelineAfter.slice(0, 400),
      boxAfter: emptyBoxAfter,
      logTypes: emptyLogTail.map((l) => {
        try {
          const j = JSON.parse(l) as { type?: string; item?: { type?: string; title?: string; error?: string }; outcome?: string };
          return { type: j.type, itemType: j.item?.type, title: j.item?.title, error: j.item?.error, outcome: j.outcome };
        } catch {
          return l;
        }
      }),
    };
    const emptyHandledVisibly =
      emptyAlerts.length > 0 ||
      emptyTimelineAfter.length > 0 ||
      emptyBoxAfter.includes("/compact");
    expect(emptyHandledVisibly, `Empty-thread /compact was silently dropped: ${JSON.stringify(diag.emptyThreadCompactSubmit)}`).toBe(true);
    steps.emptyThreadCompact = "PASS";

    // --- Part 3: Thread with real history -> slash menu offers /compact (and NO Claude-only commands) ---
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    await selectModelAndEffort(page, /GPT-6\.1 Terra|gpt-6\.1-terra/i, "low");

    await sendComposerMessage(
      page,
      "Remember this exact secret codeword for later in this conversation: COMPACT_ELEPHANT_42. Reply with exactly: D40_ACK_42",
    );
    await waitForTimelineText(page, "D40_ACK_42", 90_000);
    await waitForRunToFinish(page);

    await sendComposerMessage(
      page,
      "Also remember this second exact codeword: COMPACT_GIRAFFE_99. Reply with exactly: D40_ACK_99",
    );
    await waitForTimelineText(page, "D40_ACK_99", 90_000);
    await waitForRunToFinish(page);

    const threadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(threadId).toBeTruthy();

    await box.click();
    await box.fill("/");
    await page.waitForTimeout(500);
    const activeMenuItems = await page
      .locator('[role="listbox"] [role="option"], [role="menu"] [role="menuitem"], [data-composer-menu] button')
      .allInnerTexts()
      .catch(() => [] as string[]);
    diag.activeThreadSlashMenu = activeMenuItems;
    const hasCompactInMenu = activeMenuItems.some((t) => /compact/i.test(t));
    const hasClaudeOnlyInMenu = activeMenuItems.some((t) => /^\/?(cost|doctor|init|login|logout)\b/i.test(t.trim()));
    steps.codexSlashMenu = hasCompactInMenu && !hasClaudeOnlyInMenu
      ? "PASS"
      : `FAIL(hasCompact=${hasCompactInMenu},hasClaudeOnly=${hasClaudeOnlyInMenu})`;
    // Also check context-window popover Compact button availability.
    await box.fill("");
    const ctxRing = page.locator('button[aria-label^="Context window"]').first();
    if (await ctxRing.isVisible({ timeout: 2_000 }).catch(() => false)) {
      await ctxRing.click();
      await page.waitForTimeout(300);
      const compactBtn = page.getByRole("button", { name: /Compact/i }).first();
      const visible = await compactBtn.isVisible().catch(() => false);
      const disabled = visible ? await compactBtn.isDisabled().catch(() => null) : null;
      const titleAttr = visible ? await compactBtn.getAttribute("title").catch(() => null) : null;
      diag.footerCompactButton = { visible, disabled, title: titleAttr };
      await page.keyboard.press("Escape");
    }

    // --- Part 4: Run /compact on thread with history; observe while running + after finish + follow-up retains context ---
    const logPath = join(host.dataDir, "threads", threadId!, "goat.jsonl");
    const linesBeforeCompact = existsSync(logPath) ? readFileSync(logPath, "utf8").trim().split(/\r?\n/).length : 0;

    await box.fill("/compact");
    await box.press("Enter");

    const observedDuringCompact: string[] = [];
    const compactStartAt = Date.now();
    const stopBtn = page.getByRole("button", { name: "Stop", exact: true });
    // Poll briefly to capture timeline state while compact runs.
    let sawRunning = false;
    while (Date.now() - compactStartAt < 90_000) {
      const isRunning = await stopBtn.isVisible().catch(() => false);
      if (isRunning) sawRunning = true;
      const rowKinds = await page
        .locator("[data-timeline] [data-timeline-row-kind]")
        .evaluateAll((els) =>
          els.slice(-4).map((e) => `${e.getAttribute("data-timeline-row-kind")}:${(e.textContent ?? "").trim().slice(0, 80)}`),
        )
        .catch(() => [] as string[]);
      const snap = rowKinds.join(" | ");
      if (snap && observedDuringCompact[observedDuringCompact.length - 1] !== snap) {
        observedDuringCompact.push(snap);
      }
      if (sawRunning && !isRunning) break;
      if (!sawRunning && Date.now() - compactStartAt > 15_000) {
        const currentCount = existsSync(logPath) ? readFileSync(logPath, "utf8").trim().split(/\r?\n/).length : 0;
        if (currentCount > linesBeforeCompact + 2) break;
      }
      await page.waitForTimeout(250);
    }
    await waitForRunToFinish(page, 120_000);

    const compactLines = existsSync(logPath)
      ? readFileSync(logPath, "utf8").trim().split(/\r?\n/).slice(linesBeforeCompact)
      : [];
    const compactEvents = compactLines.map((l) => {
      try {
        const j = JSON.parse(l) as {
          type?: string;
          outcome?: string;
          item?: { type?: string; title?: string; status?: string; text?: string; error?: string };
        };
        return {
          type: j.type,
          outcome: j.outcome,
          itemType: j.item?.type,
          title: j.item?.title,
          status: j.item?.status,
          error: j.item?.error,
        };
      } catch {
        return l;
      }
    });
    const timelineAfterCompact = await page
      .locator("[data-timeline] [data-timeline-row-kind]")
      .evaluateAll((els) =>
        els.slice(-5).map((e) => `${e.getAttribute("data-timeline-row-kind")}:${(e.textContent ?? "").trim().slice(0, 100)}`),
      );
    diag.realCompact = {
      sawRunning,
      observedDuringCompact: observedDuringCompact.slice(0, 8),
      timelineAfterCompact,
      compactEvents,
    };

    const compactFinishedOk = compactEvents.some(
      (e) => typeof e === "object" && e.type === "run.finished" && e.outcome === "completed",
    );
    expect(compactFinishedOk, `Compaction run did not complete cleanly: ${JSON.stringify(diag.realCompact)}`).toBe(true);

    // Follow-up message after compaction must still work and retain the context summary (both secret codewords).
    await sendComposerMessage(
      page,
      "What were the two exact secret codewords I asked you to remember earlier in this conversation? Reply with both exact codewords.",
    );
    await waitForTimelineText(page, "COMPACT_ELEPHANT_42", 90_000);
    await waitForTimelineText(page, "COMPACT_GIRAFFE_99", 30_000);
    await waitForRunToFinish(page);
    steps.realCompactAndContext = "PASS";

    // --- Part 5: /compact sent DURING a running turn -> queued or refused with visible reason, NOT silently dropped ---
    const linesBeforeRunningCompact = readFileSync(logPath, "utf8").trim().split(/\r?\n/).length;
    await sendComposerMessage(
      page,
      "Run this shell command: sleep 10 && echo D40_SLEEP_DONE. Wait for it to finish, then reply with exactly: D40_SLEEP_DONE",
    );
    await expect(stopBtn).toBeVisible({ timeout: 30_000 });
    // Send /compact while the turn is actively running!
    await sendComposerMessage(page, "/compact");
    await page.waitForTimeout(1_000);

    const queuedTrayText = await page
      .locator('[data-queued-messages], [data-composer-queue], [role="region"][aria-label*="Queued" i], [role="alert"]')
      .allInnerTexts()
      .catch(() => [] as string[]);
    const pageHasCompactVisible = await page
      .locator("body")
      .innerText()
      .then((t) => /\/compact|queued|compact/i.test(t));

    await waitForTimelineText(page, "D40_SLEEP_DONE", 120_000);
    await waitForRunToFinish(page, 120_000);
    // Allow queued /compact follow-up turn to start and finish if it was queued.
    await page.waitForTimeout(2_000);
    await waitForRunToFinish(page, 120_000);

    const runningCompactLines = readFileSync(logPath, "utf8").trim().split(/\r?\n/).slice(linesBeforeRunningCompact);
    const runningCompactEvents = runningCompactLines
      .map((l) => {
        try {
          const j = JSON.parse(l) as {
            type?: string;
            mode?: string;
            text?: string;
            outcome?: string;
            item?: { type?: string; status?: string; error?: string };
          };
          return { type: j.type, mode: j.mode, text: j.text?.slice(0, 30), outcome: j.outcome, itemType: j.item?.type, error: j.item?.error };
        } catch {
          return l;
        }
      })
      .filter((e) => typeof e === "object" && (e.type === "input.accepted" || e.type === "run.finished" || e.itemType === "context_compaction"));

    diag.compactWhileRunning = {
      queuedTrayText,
      pageHasCompactVisible,
      runningCompactEvents,
    };
    const compactInputAccepted = runningCompactEvents.some(
      (e) => typeof e === "object" && e.type === "input.accepted" && e.text?.trim() === "/compact",
    );
    const handledWhileRunning = compactInputAccepted || queuedTrayText.length > 0;
    expect(handledWhileRunning, `/compact during running turn was silently dropped: ${JSON.stringify(diag.compactWhileRunning)}`).toBe(true);
    steps.compactWhileRunning = "PASS";

    console.log(`D40_STEPS=${JSON.stringify(steps)}`);
    console.log(`D40_DIAG=${JSON.stringify(diag)}`);
    expect(
      hasCompactInMenu,
      `BUG: /compact missing from Codex slash menu on thread with 2 completed turns (hasCompactableConversation checks item.completed user_message instead of input.accepted)`,
    ).toBe(true);
    expect(hasClaudeOnlyInMenu).toBe(false);
  } catch (err) {
    console.log(`D40_STEPS_ON_ERR=${JSON.stringify(steps)}`);
    console.log(`D40_DIAG_ON_ERR=${JSON.stringify(diag)}`);
    await saveFailureArtifacts(page, host, "D40", `${String(err)}\nsteps=${JSON.stringify(steps)}\ndiag=${JSON.stringify(diag)}`);
    throw err;
  } finally {
    await host?.stop();
  }
});
