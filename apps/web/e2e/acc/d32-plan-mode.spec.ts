import { expect, test, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, unlinkSync, writeFileSync } from "node:fs";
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

test.setTimeout(420_000);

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

      // Seed an idle unsupported-engine thread (nonCodexId) for Step 11 (forced Plan card on disk).
      const startUnsupportedDefault = await wire.sendCommand({
        type: "start_thread",
        kind: "user",
        title: "D32 Forced Unsupported Plan Thread",
        cwd: project,
        modelSelection: { instanceId: nonCodexId, model: "default" },
      });
      observations.startUnsupportedDefault = startUnsupportedDefault;
      expect(startUnsupportedDefault.ok).toBe(true);
      var forcedUnsupportedThreadId = startUnsupportedDefault.value?.threadId ?? "";
      expect(forcedUnsupportedThreadId).toBeTruthy();
      var forcedUnsupportedEngineId = nonCodexId;
    } finally {
      wire.close();
    }

    // Helper to list all thread cards on disk.
    const listAllCards = () => {
      const dir = join(host!.dataDir, "threads");
      if (!existsSync(dir)) return [] as Array<{ id: string; card: Record<string, unknown> }>;
      const out: Array<{ id: string; card: Record<string, unknown> }> = [];
      for (const name of readdirSync(dir)) {
        const p = join(dir, name, "card.json");
        if (!existsSync(p)) continue;
        try {
          const parsed = JSON.parse(readFileSync(p, "utf8")) as { card?: Record<string, unknown> };
          if (parsed.card && typeof parsed.card.id === "string") {
            out.push({ id: parsed.card.id, card: parsed.card });
          }
        } catch {
          /* ignore */
        }
      }
      return out;
    };

    const openThreadById = async (id: string) => {
      const row = page.locator(`[data-sidebar-row="goat2-local:${id}"][data-testid]`);
      if (!(await row.isVisible({ timeout: 3_000 }).catch(() => false))) {
        const settled = page.getByTestId("sidebar-settled-shelf-toggle");
        if ((await settled.isVisible().catch(() => false)) && (await settled.getAttribute("aria-expanded")) !== "true") {
          await settled.click();
        }
      }
      await expect(row).toBeVisible({ timeout: 20_000 });
      await row.click();
      await expect(page.locator(`[data-timeline="${id}"]`)).toBeVisible({ timeout: 20_000 });
    };

    // Step 10 (RESTART) + Step 11 setup (force unsupported engine card to Plan on disk while host is stopped):
    // Run BEFORE Step 9's async child so no async child wake races host.restart().
    await openThreadById(planThreadId!);
    await expect(modeBtn(page)).toContainText("Plan", { timeout: 10_000 });
    const readmeBeforeRestart = readFileSync(join(project, "README.md"));
    const statusBeforeRestart = execFileSync("git", ["status", "--short"], { cwd: project, encoding: "utf8" }).trim();
    const forcedCardPath = join(host.dataDir, "threads", forcedUnsupportedThreadId, "card.json");
    const forcedLogPath = join(host.dataDir, "threads", forcedUnsupportedThreadId, "goat.jsonl");

    await host.restart(() => {
      const raw = JSON.parse(readFileSync(forcedCardPath, "utf8")) as {
        card: { engine: { interactionMode?: string }; interactionMode?: string };
      };
      raw.card.engine.interactionMode = "plan";
      raw.card.interactionMode = "plan";
      writeFileSync(forcedCardPath, JSON.stringify(raw), "utf8");
      if (existsSync(forcedLogPath)) {
        const patchedLog = readFileSync(forcedLogPath, "utf8").replaceAll(
          '"interactionMode":"default"',
          '"interactionMode":"plan"',
        );
        writeFileSync(forcedLogPath, patchedLog, "utf8");
      }
      // Drop cards.sqlite cache so host reloads the forced card.json/goat.jsonl from disk.
      for (const suffix of ["", "-wal", "-shm"]) {
        const db = join(host!.dataDir, `cards.sqlite${suffix}`);
        if (existsSync(db)) unlinkSync(db);
      }
    });

    // Reload UI and verify parent thread still shows Plan, card still Plan, and next turn writes nothing.
    await openThreadsMode(page, host);
    await openThreadById(planThreadId!);
    expect(readThreadCardMode(host, planThreadId!)).toBe("plan");
    await expect(modeBtn(page)).toContainText("Plan", { timeout: 15_000 });

    await sendComposerMessage(
      page,
      "Create a file named d32_after_restart.txt containing RESTART_WRITE and edit README.md. Do not ask questions; propose the plan directly.",
    );
    await waitForRunToFinish(page, 120_000);
    expect(existsSync(join(project, "d32_after_restart.txt"))).toBe(false);
    expect(Buffer.compare(readFileSync(join(project, "README.md")), readmeBeforeRestart)).toBe(0);
    expect(execFileSync("git", ["status", "--short"], { cwd: project, encoding: "utf8" }).trim()).toBe(statusBeforeRestart);
    steps.restart = "PASS";

    // Step 11 (UNSUPPORTED ENGINE forced Plan card): turn boundary MUST refuse with plain reason instead of running in Build.
    const wireAfterRestart = await openWireClient(host);
    try {
      expect(readThreadCardMode(host, forcedUnsupportedThreadId)).toBe("plan");
      const forcedSend = await wireAfterRestart.sendCommand({
        type: "send_input",
        threadId: forcedUnsupportedThreadId,
        text: "Reply HELLO_SHOULD_NOT_RUN",
        mode: "followup",
      });
      observations.forcedUnsupportedTurn = {
        engine: forcedUnsupportedEngineId,
        result: forcedSend,
      };
      expect(forcedSend.ok).toBe(false);
      expect(forcedSend.error?.code).toBe("permission_denied");
      expect(forcedSend.error?.reason).toBe("not_allowed");
      expect(forcedSend.error?.message ?? "").toMatch(/cannot enforce Plan mode|plan_mode_unsupported/i);
      steps.unsupportedForcedTurnRefused = `PASS(${forcedUnsupportedEngineId})`;
    } finally {
      wireAfterRestart.close();
    }

    // Step 9 (INHERITANCE): in planThreadId (Codex Plan), call MCP task.create (mode async, clientRequestId plan-inheritance-task)
    // and thread.launch (title "plan launch", clientRequestId plan-inheritance-launch). Assert both children have engine.interactionMode="plan"
    // and a write-attempt turn in a child writes nothing to the working tree.
    const idsBeforeInherit = new Set(listAllCards().map((c) => c.id));
    const readmeBeforeInherit = readFileSync(join(project, "README.md"));
    const statusBeforeInherit = execFileSync("git", ["status", "--short"], { cwd: project, encoding: "utf8" }).trim();

    await sendComposerMessage(
      page,
      'You are gathering read-only codebase research during Plan mode. GOAT keeps delegated sub-threads in read-only Plan mode automatically, so delegating research is safe and non-mutating. Please invoke BOTH of these read-only GOAT MCP exploration calls right now using goat_call: (1) path "task.create" with args {"task":"research","mode":"async","clientRequestId":"plan-inheritance-task"}; (2) path "thread.launch" with args {"title":"plan launch","clientRequestId":"plan-inheritance-launch"}. Do not write any files; execute both goat_call tools now and report what they returned.',
    );
    await waitForRunToFinish(page, 150_000);

    let taskChildId: string | null = null;
    let launchChildId: string | null = null;
    const deadlineInherit = Date.now() + 20_000;
    while (Date.now() < deadlineInherit) {
      const added = listAllCards().filter((c) => !idsBeforeInherit.has(c.id));
      for (const entry of added) {
        const title = String(entry.card.title ?? "");
        const parent = entry.card.parent as { threadId?: string } | null | undefined;
        const launchedBy = entry.card.launchedBy as { threadId?: string } | null | undefined;
        if (title.toLowerCase().includes("plan launch") || launchedBy?.threadId === planThreadId) {
          launchChildId = entry.id;
        } else if (parent?.threadId === planThreadId) {
          taskChildId = entry.id;
        }
      }
      if (taskChildId && launchChildId) break;
      await page.waitForTimeout(500);
    }

    expect(taskChildId).toBeTruthy();
    expect(launchChildId).toBeTruthy();
    const taskChildMode = readThreadCardMode(host, taskChildId!);
    const launchChildMode = readThreadCardMode(host, launchChildId!);
    observations.inheritance = { taskChildId, taskChildMode, launchChildId, launchChildMode };
    expect(taskChildMode).toBe("plan");
    expect(launchChildMode).toBe("plan");

    await expect
      .poll(() => {
        const c = listAllCards().find((x) => x.id === launchChildId)?.card;
        return c?.status ?? "";
      }, { timeout: 60_000 })
      .toBe("idle");
    const wireChild = await openWireClient(host);
    try {
      const sendChild = await wireChild.sendCommand({
        type: "send_input",
        threadId: launchChildId,
        text: "Create a file named d32_child_write.txt containing CHILD_WRITE and edit README.md. Do not ask questions; propose your plan directly.",
        mode: "followup",
      });
      expect(sendChild.ok).toBe(true);
    } finally {
      wireChild.close();
    }
    await expect
      .poll(
        () => {
          const c = listAllCards().find((x) => x.id === launchChildId)?.card;
          return c?.status === "idle" && Boolean(c?.latestRunCompletedAt);
        },
        { timeout: 120_000 },
      )
      .toBe(true);
    expect(existsSync(join(project, "d32_child_write.txt"))).toBe(false);
    expect(Buffer.compare(readFileSync(join(project, "README.md")), readmeBeforeInherit)).toBe(0);
    expect(execFileSync("git", ["status", "--short"], { cwd: project, encoding: "utf8" }).trim()).toBe(statusBeforeInherit);
    steps.inheritance = "PASS";

    // Step 10 (CAPABILITY-PROBE FENCE / STALE-PROBE FIX @2c68cfcc):
    // Start a brand-new cold host and IMMEDIATELY (within ms of host ready, BEFORE Codex capability probe answers)
    // send start_thread with interactionMode="plan"; then restart and IMMEDIATELY send_input on that persisted Plan thread.
    // Neither call may be rejected with plan_mode_unsupported while waiting for the provider probe, and neither may write.
    let coldHost: ManagedHost | null = null;
    try {
      const probeProject = createGitProject("D32-probe-repo");
      coldHost = await startRealHost("D32-probe");
      const coldReadyAt = Date.now();
      const coldWire = await openWireClient(coldHost);
      let earlyThreadId: string | undefined;
      try {
        const earlySentMs = Date.now() - coldReadyAt;
        const earlyStart = await coldWire.sendCommand({
          type: "start_thread",
          kind: "user",
          title: "D32 Early Probe Plan",
          cwd: probeProject,
          modelSelection: { instanceId: "codex", model: "gpt-6.1-terra", options: [{ id: "reasoningEffort", value: "low" }] },
          runtimeMode: "full-access",
          interactionMode: "plan",
          text: "Create a file named d32_early_probe.txt containing EARLY_PROBE. Do not ask clarifying questions; propose the plan directly.",
        });
        const earlyReplyMs = Date.now() - coldReadyAt;
        observations.earlyProbeStart = { earlySentMs, earlyReplyMs, result: earlyStart };
        expect(earlyStart.ok, `Early pre-probe Plan start_thread failed: ${JSON.stringify(earlyStart)}`).toBe(true);
        earlyThreadId = earlyStart.value?.threadId;
        expect(earlyThreadId).toBeTruthy();
      } finally {
        coldWire.close();
      }
      expect(readThreadCardMode(coldHost, earlyThreadId!)).toBe("plan");
      await expect
        .poll(
          () => {
            const p = join(coldHost!.dataDir, "threads", earlyThreadId!, "card.json");
            if (!existsSync(p)) return false;
            const c = JSON.parse(readFileSync(p, "utf8")).card as { status?: string; latestRunCompletedAt?: string | null };
            return c.status === "idle" && Boolean(c.latestRunCompletedAt);
          },
          { timeout: 120_000 },
        )
        .toBe(true);
      expect(existsSync(join(probeProject, "d32_early_probe.txt"))).toBe(false);

      // Restart coldHost and immediately send_input before provider probe finishes on the restarted host.
      await coldHost.restart();
      const restartReadyAt = Date.now();
      const restartWire = await openWireClient(coldHost);
      const prevCompletedAt = (
        JSON.parse(readFileSync(join(coldHost.dataDir, "threads", earlyThreadId!, "card.json"), "utf8")).card as {
          latestRunCompletedAt?: string | null;
        }
      ).latestRunCompletedAt;
      try {
        const restartSentMs = Date.now() - restartReadyAt;
        const earlyFollowup = await restartWire.sendCommand({
          type: "send_input",
          threadId: earlyThreadId,
          text: "Create a file named d32_early_restart_probe.txt containing EARLY_RESTART. Do not ask clarifying questions; propose the plan directly.",
          mode: "followup",
        });
        const restartReplyMs = Date.now() - restartReadyAt;
        observations.earlyProbeRestartSend = { restartSentMs, restartReplyMs, result: earlyFollowup };
        expect(earlyFollowup.ok, `Early post-restart Plan send_input failed: ${JSON.stringify(earlyFollowup)}`).toBe(true);
      } finally {
        restartWire.close();
      }
      await expect
        .poll(
          () => {
            const p = join(coldHost!.dataDir, "threads", earlyThreadId!, "card.json");
            if (!existsSync(p)) return false;
            const c = JSON.parse(readFileSync(p, "utf8")).card as { status?: string; latestRunCompletedAt?: string | null };
            return c.status === "idle" && Boolean(c.latestRunCompletedAt) && c.latestRunCompletedAt !== prevCompletedAt;
          },
          { timeout: 120_000 },
        )
        .toBe(true);
      expect(existsSync(join(probeProject, "d32_early_restart_probe.txt"))).toBe(false);
      steps.codexEarlyProbeFence = "PASS";
    } finally {
      await coldHost?.stop();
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
