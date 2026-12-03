import { expect, test } from "@playwright/test";
import { existsSync, readdirSync, readFileSync } from "node:fs";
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

test.setTimeout(360_000);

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

test("D40 Codex /compact and provider slash commands: menu scoping, empty guard + footer agreement, running menu+footer queue, compaction + recall", async ({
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

    const listThreadDirs = () => {
      const dir = join(host!.dataDir, "threads");
      return existsSync(dir) ? readdirSync(dir) : [];
    };

    // --- Provider capability scoping (Codex has /compact; non-Codex engines without it do not) ---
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

    // --- Check (2): On a new empty thread, /compact is refused with a visible reason and starts nothing, AND footer button agrees ---
    const threadsBeforeEmpty = listThreadDirs();
    const box = composerTextbox(page);
    await box.click();
    await box.fill("/");
    await page.waitForTimeout(400);
    const emptyMenuItems = await page
      .locator('[role="listbox"] [role="option"], [role="menu"] [role="menuitem"], [data-composer-menu] button')
      .allInnerTexts()
      .catch(() => [] as string[]);
    expect(emptyMenuItems.some((t) => /\/compact\b/i.test(t))).toBe(false);

    // Check footer Context Window Compact button on empty new thread BEFORE typing /compact.
    await box.fill("");
    const ctxRing = page.locator('button[aria-label^="Context window"]').first();
    await expect(ctxRing).toBeVisible({ timeout: 10_000 });
    await ctxRing.click();
    await page.waitForTimeout(300);
    const emptyFooterPopoverText = await page
      .locator('[role="dialog"], [data-base-ui-popover-popup], [data-slot="popover-content"]')
      .last()
      .innerText()
      .catch(() => "");
    const emptyFooterCompactBtn = page.getByRole("button", { name: /Compact/i }).first();
    const emptyFooterVisible = await emptyFooterCompactBtn.isVisible().catch(() => false);
    const emptyFooterDisabled = emptyFooterVisible ? await emptyFooterCompactBtn.isDisabled().catch(() => null) : null;
    const emptyFooterTitle = emptyFooterVisible
      ? await emptyFooterCompactBtn.getAttribute("title").catch(() => null)
      : null;
    await page.keyboard.press("Escape");

    // Submit /compact directly on empty new thread: must show visible refusal reason and start 0 threads!
    await box.click();
    await box.fill("/compact");
    await box.press("Enter");
    // When /compact is highlighted in the slash menu, first Enter accepts the menu completion; second Enter submits.
    await page.waitForTimeout(200);
    if (/^\/compact\b/i.test((await box.innerText().catch(() => "")).trim())) {
      await box.press("Enter");
    }
    await page.waitForTimeout(1_500);

    const threadsAfterEmpty = listThreadDirs();
    const emptyAlerts = await page.locator('[role="alert"]').allInnerTexts().catch(() => [] as string[]);
    const emptyPageNotice = await page
      .locator('[role="alert"], [role="status"], [data-composer-error]')
      .allInnerTexts()
      .catch(() => [] as string[]);
    const emptyTimelineCount = await page.locator("[data-timeline]").count();

    diag.check2EmptyThread = {
      threadsCreated: threadsAfterEmpty.length - threadsBeforeEmpty.length,
      emptyTimelineCount,
      alerts: emptyAlerts,
      notices: emptyPageNotice,
      footer: {
        visible: emptyFooterVisible,
        disabled: emptyFooterDisabled,
        title: emptyFooterTitle,
        popoverText: emptyFooterPopoverText.slice(0, 250),
      },
    };
    expect(threadsAfterEmpty.length, `Empty /compact must start nothing: ${JSON.stringify(diag.check2EmptyThread)}`).toBe(
      threadsBeforeEmpty.length,
    );
    expect(emptyTimelineCount).toBe(0);
    const refusalText = [...emptyAlerts, ...emptyPageNotice].join(" ").trim();
    expect(
      refusalText.length > 0 && /start|conversation|message|compact|first/i.test(refusalText),
      `Expected visible refusal reason for empty-thread /compact: ${JSON.stringify(diag.check2EmptyThread)}`,
    ).toBe(true);
    expect(emptyFooterVisible, "Footer Compact button should be visible on empty thread").toBe(true);
    expect(emptyFooterDisabled, "Footer Compact button should be disabled on empty thread").toBe(true);
    steps.check2EmptyRefusedAndFooterAgrees = "PASS";

    // --- Check (1): /compact appears in Codex slash menu on a real thread after ONE exchange ---
    await box.click();
    await box.fill("");
    await sendComposerMessage(
      page,
      "Remember this exact secret codeword for later in this conversation: COMPACT_ELEPHANT_42. Reply with exactly: D40_ACK_42",
    );
    await waitForTimelineText(page, "D40_ACK_42", 90_000);
    await waitForRunToFinish(page);

    const threadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(threadId).toBeTruthy();

    await box.click();
    await box.fill("/");
    await page.waitForTimeout(400);
    const menuAfterOneExchange = await page
      .locator('[role="listbox"] [role="option"], [role="menu"] [role="menuitem"], [data-composer-menu] button')
      .allInnerTexts()
      .catch(() => [] as string[]);
    const hasCompactAfterOne = menuAfterOneExchange.some((t) => /\/compact\b/i.test(t));
    const hasClaudeOnly = menuAfterOneExchange.some((t) => /^\/?(cost|doctor|init|login|logout)\b/i.test(t.trim()));
    diag.check1MenuAfterOneExchange = {
      top5: menuAfterOneExchange.slice(0, 5),
      hasCompactAfterOne,
      hasClaudeOnly,
    };
    expect(
      hasCompactAfterOne,
      `Expected /compact in Codex slash menu after 1 exchange: ${JSON.stringify(menuAfterOneExchange.slice(0, 8))}`,
    ).toBe(true);
    expect(hasClaudeOnly).toBe(false);
    steps.check1MenuAfterOneExchange = "PASS";

    // Add a second codeword for a richer recall check before compacting.
    await box.fill("");
    await sendComposerMessage(
      page,
      "Also remember this second exact codeword: COMPACT_GIRAFFE_99. Reply with exactly: D40_ACK_99",
    );
    await waitForTimelineText(page, "D40_ACK_99", 90_000);
    await waitForRunToFinish(page);

    // --- Check (4): Run /compact from slash menu, observe timeline during & after, and verify context recall ---
    const logPath = join(host.dataDir, "threads", threadId!, "goat.jsonl");
    const linesBeforeCompact = readFileSync(logPath, "utf8").trim().split(/\r?\n/).length;

    await box.click();
    await box.fill("/compact");
    await box.press("Enter");
    // When /compact is highlighted in the slash menu, first Enter accepts the menu completion; second Enter submits.
    await page.waitForTimeout(200);
    if (/^\/compact\b/i.test((await box.innerText().catch(() => "")).trim())) {
      await box.press("Enter");
    }

    const stopBtn = page.getByRole("button", { name: "Stop", exact: true });
    const observedDuringCompact: string[] = [];
    const compactStartAt = Date.now();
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
        const currentCount = readFileSync(logPath, "utf8").trim().split(/\r?\n/).length;
        if (currentCount > linesBeforeCompact + 2) break;
      }
      await page.waitForTimeout(200);
    }
    await waitForRunToFinish(page, 120_000);

    const compactLines = readFileSync(logPath, "utf8").trim().split(/\r?\n/).slice(linesBeforeCompact);
    const compactFinishedOk = compactLines.some((l) => l.includes('"type":"compaction"') || l.includes('"type":"run.finished"'));
    const timelineTextAfterCompact = await page.locator("[data-timeline]").first().innerText();
    expect(compactFinishedOk).toBe(true);
    expect(timelineTextAfterCompact).toMatch(/Context compacted/i);

    await sendComposerMessage(
      page,
      "What were the two exact secret codewords I asked you to remember earlier in this conversation? Reply with both exact codewords.",
    );
    await waitForTimelineText(page, "COMPACT_ELEPHANT_42", 90_000);
    await waitForTimelineText(page, "COMPACT_GIRAFFE_99", 30_000);
    await waitForRunToFinish(page);
    diag.check4CompactionAndRecall = {
      sawRunning,
      observedDuringCompact: observedDuringCompact.slice(0, 6),
      recalledBoth: true,
    };
    steps.check4CompactionAndRecall = "PASS";

    // --- Check (3a): During a running turn, /compact picked from the SLASH MENU queues and runs after the turn ---
    const linesBeforeMenuQueue = readFileSync(logPath, "utf8").trim().split(/\r?\n/).length;
    await sendComposerMessage(
      page,
      "Run this shell command: sleep 8 && echo D40_MENU_SLEEP_DONE. Wait for it to finish, then reply with exactly: D40_MENU_SLEEP_DONE",
    );
    await expect(stopBtn).toBeVisible({ timeout: 30_000 });

    await box.click();
    await box.fill("/comp");
    const menuCompactOpt = page
      .locator('[role="listbox"] [role="option"], [role="menu"] [role="menuitem"], [data-composer-menu] button')
      .filter({ hasText: /\/compact\b/i })
      .first();
    await expect(menuCompactOpt).toBeVisible({ timeout: 5_000 });
    await menuCompactOpt.click();
    // If clicking the menu option inserts "/compact" into the composer without immediately submitting, press Enter.
    await page.waitForTimeout(300);
    const boxTextAfterMenuPick = (await box.innerText().catch(() => "")).trim();
    if (/^\/compact\b/i.test(boxTextAfterMenuPick)) {
      await box.press("Enter");
    }

    await waitForTimelineText(page, "D40_MENU_SLEEP_DONE", 120_000);
    await waitForRunToFinish(page, 120_000);
    await expect
      .poll(() => {
        const added = readFileSync(logPath, "utf8").trim().split(/\r?\n/).slice(linesBeforeMenuQueue);
        return added.filter((l) => l.includes('"type":"compaction"')).length;
      }, { timeout: 60_000 })
      .toBeGreaterThanOrEqual(1);
    await waitForRunToFinish(page, 120_000);

    const menuQueueLines = readFileSync(logPath, "utf8").trim().split(/\r?\n/).slice(linesBeforeMenuQueue);
    const menuQueuedAsFollowup = menuQueueLines.some(
      (l) => l.includes('"type":"input.accepted"') && l.includes('"/compact"') && l.includes('"mode":"followup"'),
    );
    expect(menuQueuedAsFollowup, "Menu /compact during running turn should queue as mode=followup").toBe(true);

    // --- Check (3b): During a running turn, /compact clicked from the FOOTER Context Window queues and runs after the turn ---
    const linesBeforeFooterQueue = readFileSync(logPath, "utf8").trim().split(/\r?\n/).length;
    await sendComposerMessage(
      page,
      "Run this shell command: sleep 8 && echo D40_FOOTER_SLEEP_DONE. Wait for it to finish, then reply with exactly: D40_FOOTER_SLEEP_DONE",
    );
    await expect(stopBtn).toBeVisible({ timeout: 30_000 });

    await ctxRing.click();
    const footerCompactBtn = page.getByRole("button", { name: /Compact/i }).first();
    await expect(footerCompactBtn).toBeVisible({ timeout: 5_000 });
    await expect(footerCompactBtn).toBeEnabled({ timeout: 5_000 });
    await footerCompactBtn.click();
    await page.keyboard.press("Escape");

    await waitForTimelineText(page, "D40_FOOTER_SLEEP_DONE", 120_000);
    await waitForRunToFinish(page, 120_000);
    await expect
      .poll(() => {
        const added = readFileSync(logPath, "utf8").trim().split(/\r?\n/).slice(linesBeforeFooterQueue);
        return added.filter((l) => l.includes('"type":"compaction"')).length;
      }, { timeout: 60_000 })
      .toBeGreaterThanOrEqual(1);
    await waitForRunToFinish(page, 120_000);

    const footerQueueLines = readFileSync(logPath, "utf8").trim().split(/\r?\n/).slice(linesBeforeFooterQueue);
    const footerQueuedAsFollowup = footerQueueLines.some(
      (l) => l.includes('"type":"input.accepted"') && l.includes('"/compact"') && l.includes('"mode":"followup"'),
    );
    expect(footerQueuedAsFollowup, "Footer Compact during running turn should queue as mode=followup").toBe(true);

    diag.check3RunningQueue = {
      menuQueuedAsFollowup,
      footerQueuedAsFollowup,
      menuCompactionCount: menuQueueLines.filter((l) => l.includes('"type":"compaction"')).length,
      footerCompactionCount: footerQueueLines.filter((l) => l.includes('"type":"compaction"')).length,
    };
    steps.check3RunningMenuAndFooterQueue = "PASS";

    console.log(`D40_STEPS=${JSON.stringify(steps)}`);
    console.log(`D40_DIAG=${JSON.stringify(diag)}`);
  } catch (err) {
    console.log(`D40_STEPS_ON_ERR=${JSON.stringify(steps)}`);
    console.log(`D40_DIAG_ON_ERR=${JSON.stringify(diag)}`);
    await saveFailureArtifacts(page, host, "D40", `${String(err)}\nsteps=${JSON.stringify(steps)}\ndiag=${JSON.stringify(diag)}`);
    throw err;
  } finally {
    await host?.stop();
  }
});
