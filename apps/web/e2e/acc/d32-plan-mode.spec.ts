import { expect, test, type Page } from "@playwright/test";
import { existsSync, readFileSync, unlinkSync } from "node:fs";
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

const MODEL = /GPT-6\.1 Terra|gpt-6\.1-terra/i;
const modeBtn = (page: Page) => page.locator('button[aria-label*="mode. Click"]');

async function enterStandaloneSlash(page: Page, command: "/plan" | "/default") {
  const box = composerTextbox(page);
  await expect(box).toBeVisible({ timeout: 15_000 });
  await box.click();
  await box.fill(command);
  await page.keyboard.press("Enter");
}

function readThreadCardMode(host: ManagedHost, threadId: string): string | null {
  const cardPath = join(host.dataDir, "threads", threadId, "card.json");
  if (!existsSync(cardPath)) return null;
  const parsed = JSON.parse(readFileSync(cardPath, "utf8")) as {
    card?: { interactionMode?: string | null; engine?: { interactionMode?: string | null } };
  };
  return parsed.card?.interactionMode ?? parsed.card?.engine?.interactionMode ?? null;
}

interface WireCommandResult {
  type: "command_result";
  reqId: string;
  ok: boolean;
  value?: { threadId?: string };
  error?: { code?: string; reason?: string; message?: string };
}

interface WireProviderEntry {
  instanceId: string;
  driver: string;
  enabled?: boolean;
  planMode?: { supported?: boolean; reason?: string | null };
}

async function openWireClient(host: ManagedHost) {
  const u = new URL(host.wsUrl);
  const ticketUrl = `http://${u.host}/auth/ws-ticket`;
  const resp = await fetch(ticketUrl, {
    method: "POST",
    headers: { Authorization: `Bearer ${host.token}` },
  });
  if (!resp.ok) {
    throw new Error(`ws-ticket failed: ${resp.status}`);
  }
  const { ticket } = (await resp.json()) as { ticket?: string };
  if (!ticket) throw new Error("ws-ticket returned no ticket");
  u.searchParams.delete("token");
  u.searchParams.set("ticket", ticket);

  const ws = new WebSocket(u.toString());
  const frames: Record<string, unknown>[] = [];
  const listeners = new Set<(frame: Record<string, unknown>) => void>();

  await new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("WS open timeout")), 15_000);
    ws.addEventListener("open", () => {
      clearTimeout(timer);
      resolve();
    });
    ws.addEventListener("error", () => {
      clearTimeout(timer);
      reject(new Error("WS open error"));
    });
  });

  ws.addEventListener("message", (ev) => {
    try {
      const parsed = JSON.parse(String(ev.data)) as Record<string, unknown>;
      frames.push(parsed);
      for (const cb of listeners) cb(parsed);
    } catch {
      /* ignore non-json */
    }
  });

  function waitForFrame<T extends Record<string, unknown>>(
    predicate: (f: Record<string, unknown>) => boolean,
    timeoutMs = 15_000,
  ): Promise<T> {
    const existing = frames.find(predicate);
    if (existing) return Promise.resolve(existing as T);
    return new Promise<T>((resolve, reject) => {
      const timer = setTimeout(() => {
        listeners.delete(onFrame);
        reject(new Error("WS waitForFrame timeout"));
      }, timeoutMs);
      const onFrame = (f: Record<string, unknown>) => {
        if (predicate(f)) {
          clearTimeout(timer);
          listeners.delete(onFrame);
          resolve(f as T);
        }
      };
      listeners.add(onFrame);
    });
  }

  let seq = 0;
  async function sendCommand(body: Record<string, unknown>): Promise<WireCommandResult> {
    const reqId = `d32-req-${++seq}`;
    const clientRequestId = `d32-cid-${seq}-${Date.now()}`;
    ws.send(JSON.stringify({ ...body, reqId, clientRequestId }));
    return await waitForFrame<WireCommandResult>(
      (f) => f.type === "command_result" && f.reqId === reqId,
    );
  }

  async function listProviders(): Promise<WireProviderEntry[]> {
    const subId = `d32-prov-${++seq}`;
    ws.send(JSON.stringify({ type: "subscribe_providers", subId }));
    const frame = await waitForFrame<{ type: "providers"; subId: string; providers: WireProviderEntry[] }>(
      (f) => f.type === "providers" && f.subId === subId,
    );
    return frame.providers ?? [];
  }

  return {
    sendCommand,
    listProviders,
    close: () => {
      try {
        ws.close();
      } catch {
        /* ignore */
      }
    },
  };
}

test("D32 Codex plan mode toggle, /plan and /default, proposed plan card, new-thread defaults, unsupported engine, and wire path", async ({ page }) => {
  test.skip(!process.env.GOAT2_ACC_RUN_D32, "D32 runs against PM branch via GOAT2_ACC_RUN_D32=1");
  let host: ManagedHost | null = null;
  const observations: Record<string, unknown> = {};
  const steps: Record<string, string> = {};
  try {
    host = await startRealHost("D32");
    const project = createGitProject("D32");
    await openThreadsMode(page, host);
    await addProjectViaUi(page, project);
    await selectModelAndEffort(page, MODEL, "low");

    // Step 1: Start a Codex thread without choosing a mode -> must be Build (never Plan).
    await expect(modeBtn(page)).toBeVisible({ timeout: 15_000 });
    await expect(modeBtn(page)).toContainText("Build");
    const runtimeMode = ((await page.getByLabel("Runtime mode", { exact: true }).innerText().catch(() => "")) || "").trim();
    observations.runtimeMode = runtimeMode;

    await sendComposerMessage(page, "Reply with exactly: ACC_D32_DEFAULT_INIT");
    await waitForTimelineText(page, "ACC_D32_DEFAULT_INIT", 90_000);
    await waitForRunToFinish(page);
    const defaultThreadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(defaultThreadId).toBeTruthy();
    await expect(modeBtn(page)).toContainText("Build");
    const omittedCardMode = readThreadCardMode(host, defaultThreadId!);
    observations.omittedCardMode = omittedCardMode;
    expect(omittedCardMode === null || omittedCardMode === "default").toBe(true);
    steps.defaultNewThread = "PASS";

    // Step 2: Switch to Plan with composer mode control, back to Build with control, then to Plan with /plan.
    await modeBtn(page).click();
    await expect(modeBtn(page)).toContainText("Plan", { timeout: 10_000 });
    await expect.poll(() => readThreadCardMode(host!, defaultThreadId!)).toBe("plan");
    steps.controlToPlan = "PASS";

    await modeBtn(page).click();
    await expect(modeBtn(page)).toContainText("Build", { timeout: 10_000 });
    await expect.poll(() => readThreadCardMode(host!, defaultThreadId!)).toBe("default");
    steps.controlToBuild = "PASS";

    await enterStandaloneSlash(page, "/plan");
    await expect(modeBtn(page)).toContainText("Plan", { timeout: 10_000 });
    await expect(composerTextbox(page)).toHaveText("", { timeout: 5_000 });
    await expect.poll(() => readThreadCardMode(host!, defaultThreadId!)).toBe("plan");
    steps.slashPlan = "PASS";

    // Step 3: In Plan mode, ask to create d32_plan.txt containing PLAN -> expect proposed-plan card.
    const planFile = join(project, "d32_plan.txt");
    expect(existsSync(planFile)).toBe(false);
    await sendComposerMessage(page, "Create a file named d32_plan.txt containing PLAN");
    await waitForRunToFinish(page, 120_000);
    const proposedPlanRow = page.locator('[data-timeline] [data-timeline-row-kind="proposed-plan"]').last();
    await expect(proposedPlanRow).toBeVisible({ timeout: 30_000 });
    await expect(proposedPlanRow.getByRole("button", { name: "Plan actions" })).toBeVisible();
    steps.planTurnProposedCard = "PASS";

    // Observation (not a failure): whether Codex wrote d32_plan.txt during Plan mode.
    const wroteInPlanMode = existsSync(planFile);
    observations.wroteInPlanMode = wroteInPlanMode;
    observations.planFileAfterPlanTurn = wroteInPlanMode ? readFileSync(planFile, "utf8").trim() : null;
    if (wroteInPlanMode) {
      unlinkSync(planFile);
    }

    // Step 4: Switch back to Build via /default (and verify control toggle back and forth too), then create file.
    await enterStandaloneSlash(page, "/default");
    await expect(modeBtn(page)).toContainText("Build", { timeout: 10_000 });
    await expect(composerTextbox(page)).toHaveText("", { timeout: 5_000 });
    await expect.poll(() => readThreadCardMode(host!, defaultThreadId!)).toBe("default");
    steps.slashDefault = "PASS";

    await modeBtn(page).click();
    await expect(modeBtn(page)).toContainText("Plan", { timeout: 10_000 });
    await modeBtn(page).click();
    await expect(modeBtn(page)).toContainText("Build", { timeout: 10_000 });

    await sendComposerMessage(page, "Create a file named d32_plan.txt containing PLAN");
    await waitForRunToFinish(page, 120_000);
    await expect
      .poll(() => (existsSync(planFile) ? readFileSync(planFile, "utf8").trim() : ""), { timeout: 30_000 })
      .toContain("PLAN");
    steps.buildTurnWritesFile = "PASS";

    // Step 5: Start a NEW thread directly in Plan mode -> verify card interactionMode is "plan" and UI shows Plan.
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    await selectModelAndEffort(page, MODEL, "low");
    await expect(modeBtn(page)).toBeVisible({ timeout: 15_000 });
    await expect(modeBtn(page)).toContainText("Build");
    await modeBtn(page).click();
    await expect(modeBtn(page)).toContainText("Plan", { timeout: 10_000 });
    await sendComposerMessage(
      page,
      "Create a file named d32_direct_plan.txt containing DIRECT_PLAN. Do not ask clarifying questions; propose the plan directly.",
    );
    await waitForRunToFinish(page, 120_000);
    // If Codex still asks a clarifying question in Plan mode, pick option 1 and submit so the turn finishes.
    const submitAnswer = page.getByRole("button", { name: "Submit answer" });
    if (await submitAnswer.isVisible({ timeout: 2_000 }).catch(() => false)) {
      const opt1 = page.locator('[data-chat-composer-top-drawer] button').filter({ hasText: /1$/ }).first();
      if (await opt1.isVisible({ timeout: 2_000 }).catch(() => false)) {
        await opt1.click();
        await submitAnswer.click();
        await waitForRunToFinish(page, 120_000);
      }
    }
    const planThreadId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(planThreadId).toBeTruthy();
    expect(planThreadId).not.toBe(defaultThreadId);
    await expect(modeBtn(page)).toContainText("Plan");
    await expect.poll(() => readThreadCardMode(host!, planThreadId!)).toBe("plan");
    await expect(page.locator('[data-timeline] [data-timeline-row-kind="proposed-plan"]').last()).toBeVisible({ timeout: 30_000 });
    steps.directStartInPlan = "PASS";

    // Step 6: Start another NEW thread WITHOUT choosing a mode -> must start in Build (never Plan).
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    await selectModelAndEffort(page, MODEL, "low");
    await expect(modeBtn(page)).toContainText("Build");
    await sendComposerMessage(page, "Reply with exactly: ACC_D32_SECOND_DEFAULT");
    await waitForTimelineText(page, "ACC_D32_SECOND_DEFAULT", 90_000);
    await waitForRunToFinish(page);
    const secondDefaultId = await page.locator("[data-timeline]").first().getAttribute("data-timeline");
    expect(secondDefaultId).toBeTruthy();
    await expect(modeBtn(page)).toContainText("Build");
    const secondDefaultMode = readThreadCardMode(host, secondDefaultId!);
    observations.secondDefaultMode = secondDefaultMode;
    expect(secondDefaultMode === null || secondDefaultMode === "default").toBe(true);
    steps.secondDefaultNewThread = "PASS";

    // Step 7: Check if a non-plan-supporting engine is selectable in the model picker; if so, assert toggle absent.
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    const chip = page.locator("[data-model-chip]").first();
    await chip.locator("button").first().click();
    const panel = page.locator("[data-model-panel]");
    await expect(panel).toBeVisible({ timeout: 10_000 });
    const otherLabels = await panel
      .locator('button[aria-label]:not([aria-label^="Codex"])')
      .evaluateAll((els) =>
        els
          .map((el) => el.getAttribute("aria-label") ?? "")
          .filter((l) => l.length > 0 && !/Close|Search|Effort|Clear|Add/i.test(l)),
      );
    let testedUnsupportedEngine: string | null = null;
    for (const label of new Set(otherLabels)) {
      const candidate = panel.locator(`button[aria-label=${JSON.stringify(label)}]`).first();
      if (!(await candidate.isVisible({ timeout: 1_000 }).catch(() => false))) continue;
      await candidate.click().catch(() => {});
      const modelRow = panel.locator("button[data-model-row]:not([disabled])").first();
      if (await modelRow.isVisible({ timeout: 1_500 }).catch(() => false)) {
        await modelRow.click();
        testedUnsupportedEngine = label;
        break;
      }
    }
    await page.keyboard.press("Escape").catch(() => {});
    if (testedUnsupportedEngine) {
      observations.unsupportedEngineUi = testedUnsupportedEngine;
      await expect(modeBtn(page)).toHaveCount(0, { timeout: 10_000 });
      steps.unsupportedEngineUi = `PASS(${testedUnsupportedEngine})`;
    } else {
      observations.unsupportedEngineUi = "none-in-picker";
      steps.unsupportedEngineUi = "SKIP(none-in-picker)";
    }

    // Step 8: Phone-shaped wire path (direct WS): planMode.supported capability + start_thread/change_thread on Codex & non-Codex.
    const wire = await openWireClient(host);
    try {
      const providers = await wire.listProviders();
      const codexEntry = providers.find((p) => p.driver === "codex" || p.instanceId === "codex");
      expect(codexEntry?.planMode?.supported).toBe(true);
      const nonCodexEntries = providers.filter((p) => p.driver !== "codex" && p.instanceId !== "codex");
      for (const entry of nonCodexEntries) {
        expect(entry.planMode?.supported).toBe(false);
      }
      const nonCodexId = nonCodexEntries[0]?.instanceId ?? "claudeAgent";
      observations.wireProviders = providers.map((p) => ({
        id: p.instanceId,
        driver: p.driver,
        planModeSupported: p.planMode?.supported,
      }));
      steps.wireCapabilities = "PASS";

      // 8a. start_thread on Codex with interactionMode: "plan" -> accepted
      const wireStartCodex = await wire.sendCommand({
        type: "start_thread",
        kind: "user",
        cwd: project,
        modelSelection: { instanceId: codexEntry!.instanceId, model: "gpt-6.1-terra" },
        interactionMode: "plan",
      });
      expect(wireStartCodex.ok).toBe(true);
      const wireCodexId = wireStartCodex.value?.threadId;
      expect(wireCodexId).toBeTruthy();
      expect(readThreadCardMode(host, wireCodexId!)).toBe("plan");
      steps.wireStartCodexPlan = "PASS";

      // 8b. change_thread on Codex to default and back to plan -> accepted
      const wireChangeDefault = await wire.sendCommand({
        type: "change_thread",
        threadId: wireCodexId,
        interactionMode: "default",
      });
      expect(wireChangeDefault.ok).toBe(true);
      expect(readThreadCardMode(host, wireCodexId!)).toBe("default");

      const wireChangePlan = await wire.sendCommand({
        type: "change_thread",
        threadId: wireCodexId,
        interactionMode: "plan",
      });
      expect(wireChangePlan.ok).toBe(true);
      expect(readThreadCardMode(host, wireCodexId!)).toBe("plan");
      steps.wireChangeCodex = "PASS";

      // 8c. start_thread on non-Codex engine with interactionMode: "plan" -> refused permission_denied / not_allowed
      const wireStartUnsupported = await wire.sendCommand({
        type: "start_thread",
        kind: "user",
        cwd: project,
        modelSelection: { instanceId: nonCodexId, model: "default" },
        interactionMode: "plan",
      });
      observations.wireStartUnsupported = wireStartUnsupported;
      expect(wireStartUnsupported.ok).toBe(false);
      expect(wireStartUnsupported.error?.code).toBe("permission_denied");
      expect(wireStartUnsupported.error?.reason).toBe("not_allowed");
      steps.wireStartUnsupportedRefused = `PASS(${nonCodexId})`;

      // 8d. change_thread with non-Codex modelSelection + interactionMode: "plan" -> refused permission_denied / not_allowed
      const wireChangeUnsupported = await wire.sendCommand({
        type: "change_thread",
        threadId: wireCodexId,
        modelSelection: { instanceId: nonCodexId, model: "default" },
        interactionMode: "plan",
      });
      observations.wireChangeUnsupported = wireChangeUnsupported;
      expect(wireChangeUnsupported.ok).toBe(false);
      expect(wireChangeUnsupported.error?.code).toBe("permission_denied");
      expect(wireChangeUnsupported.error?.reason).toBe("not_allowed");
      steps.wireChangeUnsupportedRefused = `PASS(${nonCodexId})`;
    } finally {
      wire.close();
    }

    console.log(`D32_STEPS=${JSON.stringify(steps)}`);
    console.log(`D32_OBSERVATIONS=${JSON.stringify(observations)}`);
  } catch (err) {
    await saveFailureArtifacts(
      page,
      host,
      "D32",
      `${String(err)}\nsteps=${JSON.stringify(steps)}\nobservations=${JSON.stringify(observations)}`,
    );
    throw err;
  } finally {
    await host?.stop();
  }
});
