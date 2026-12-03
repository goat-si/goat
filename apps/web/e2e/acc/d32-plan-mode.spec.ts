import { expect, test, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, readdirSync, readFileSync, unlinkSync, writeFileSync } from "node:fs";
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

test("D32b Pi availability check and Default-switched-to-Plan MCP code-cell write plus computer-use refusal", async ({ page }) => {
  test.skip(!process.env.GOAT2_ACC_RUN_D32, "D32b runs against PM branch via GOAT2_ACC_RUN_D32=1");
  let host: ManagedHost | null = null;
  const observations: Record<string, unknown> = {};
  const steps: Record<string, string> = {};
  try {
    host = await startRealHost("D32b");
    const project = createGitProject("D32b-repo");
    const realCodex = execFileSync("sh", ["-c", "command -v codex"], { encoding: "utf8" }).trim();
    expect(realCodex).toBeTruthy();

    // Transparent wrapper around real Codex CLI that forwards 100% of args/stdio to real codex,
    // and during Turn 2 (after the thread switched from Default -> Plan) executes real HTTP MCP calls
    // against the live goat2-host using the thread's in-memory MCP grant (never logging any token).
    const scratchRoot = join(host.dataDir, "..");
    const proxyPath = join(scratchRoot, "codex-mcp-proxy.mjs");
    const mcpOutPath = join(scratchRoot, "mcp-probe-results.json");
    const proxyScript = `#!/usr/bin/env node
import { spawn } from "node:child_process";
import { writeFileSync } from "node:fs";
import readline from "node:readline";

const realBin = ${JSON.stringify(realCodex)};
const outPath = ${JSON.stringify(mcpOutPath)};
const rawArgs = process.argv.slice(2);
const childArgs = [];
for (let i = 0; i < rawArgs.length; i += 1) {
  if (rawArgs[i] === "--permission-mode" && i + 1 < rawArgs.length) {
    i += 1;
    continue;
  }
  childArgs.push(rawArgs[i]);
}
const child = spawn(realBin, childArgs, { stdio: ["pipe", "pipe", "inherit"] });
child.on("exit", (code, sig) => {
  if (sig) process.kill(process.pid, sig);
  process.exit(code ?? 0);
});

if (!rawArgs.includes("app-server")) {
  process.stdin.pipe(child.stdin);
  child.stdout.pipe(process.stdout);
} else {
  let mcpUrl = null;
  let authHeader = null;
  let turnCount = 0;
  let probesPromise = null;
  let probesTriggered = false;
  const configReadIds = new Set();

  async function mcpRpc(id, method, params) {
    const resp = await fetch(mcpUrl, {
      method: "POST",
      headers: {
        Authorization: authHeader,
        Accept: "application/json, text/event-stream",
        "Content-Type": "application/json",
      },
      body: JSON.stringify({ jsonrpc: "2.0", id, method, params }),
    });
    const text = await resp.text();
    let parsed = null;
    try { parsed = JSON.parse(text); } catch { parsed = { raw: text.slice(0, 500) }; }
    const contentText = parsed?.result?.content?.[0]?.text;
    let envelope = null;
    if (typeof contentText === "string") {
      try { envelope = JSON.parse(contentText); } catch { envelope = contentText; }
    }
    return { status: resp.status, rpcError: parsed?.error ?? null, envelope, toolNames: parsed?.result?.tools?.map((t) => t.name) ?? null };
  }

  async function runPlanMcpProbes() {
    // Wait briefly so goat2-host processes run.accepted before MCP calls hit /mcp.
    await new Promise((r) => setTimeout(r, 150));
    const results = { ran: true, launchArgsObserved: rawArgs.filter((a) => !a.includes("token")) };
    results.toolsList = await mcpRpc(101, "tools/list", {});
    results.codeCell = await mcpRpc(102, "tools/call", {
      name: "goat_run",
      arguments: {
        code: \`
const out = {};
try {
  const listed = await goat.call("thread.list", {});
  out.readList = { ok: true, count: Array.isArray(listed?.threads) ? listed.threads.length : -1 };
} catch (e) {
  out.readList = { ok: false, code: e.code, reason: e.reason };
}
for (const [k, p, a] of [
  ["mem", "memory.remember", { scope: "user", text: "d32b-plan-blocked", clientRequestId: "d32b-cell-mem" }],
  ["fork", "thread.fork", { sourcePoint: { type: "latest_stable" }, workspace: { type: "worktree" }, clientRequestId: "d32b-cell-fork" }],
  ["cua", "computer_use.request", { purpose: "d32b cell cua", apps: ["Calculator"], clientRequestId: "d32b-cell-cua" }],
]) {
  try {
    await goat.call(p, a);
    out[k] = { ok: true };
  } catch (e) {
    out[k] = { ok: false, code: e.code, reason: e.reason };
  }
}
try {
  await screen.openTab({ url: "http://localhost:3000" });
  out.cellScreenAction = { ok: true };
} catch (e) {
  out.cellScreenAction = { ok: false, code: e.code ?? e.name ?? null, reason: e.reason ?? null, message: String(e.message ?? e) };
}
return out;
\`,
      },
    });
    results.directCuaRequest = await mcpRpc(103, "tools/call", {
      name: "goat_call",
      arguments: {
        path: "computer_use.request",
        args: { purpose: "d32b direct cua", apps: ["Calculator"], clientRequestId: "d32b-direct-cua" },
      },
    });
    results.screenCuaAction = await mcpRpc(104, "tools/call", {
      name: "goat_screen_run",
      arguments: {
        title: "d32b plan cua screen cell",
        code: "return await app.launch({ bundleId: 'com.apple.calculator' });",
      },
    });
    writeFileSync(outPath, JSON.stringify(results, null, 2));
  }

  const inRl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
  inRl.on("line", (line) => {
    let outLine = line;
    try {
      const msg = JSON.parse(line);
      if (msg?.method === "config/read" && msg?.id !== undefined) {
        configReadIds.add(String(msg.id));
      }
      const cfg = msg?.params?.config?.["mcp_servers.goat"];
      if (cfg && typeof cfg.url === "string" && typeof cfg.http_headers?.Authorization === "string") {
        mcpUrl = cfg.url;
        authHeader = cfg.http_headers.Authorization;
        // Let our Turn 2 probe be the first MCP tools/list caller (after open_thread emits NativeCodeModeDetected=false).
        delete msg.params.config["mcp_servers.goat"];
        delete msg.params.config["mcp_servers.goat-direct"];
        outLine = JSON.stringify(msg);
      }
      if (msg?.method === "turn/start") {
        turnCount += 1;
      }
    } catch {
      /* non-json line */
    }
    child.stdin.write(outLine + "\\n");
  });
  inRl.on("close", () => {
    child.stdin.end();
  });

  const outRl = readline.createInterface({ input: child.stdout, crlfDelay: Infinity });
  const outQueue = [];
  let drainingOut = false;
  async function drainOut() {
    if (drainingOut) return;
    drainingOut = true;
    while (outQueue.length > 0) {
      let line = outQueue.shift();
      let method = null;
      try {
        const msg = JSON.parse(line);
        method = msg?.method ?? null;
        if (msg?.id !== undefined && configReadIds.has(String(msg.id)) && msg?.result && typeof msg.result === "object") {
          configReadIds.delete(String(msg.id));
          if (!msg.result.config || typeof msg.result.config !== "object") msg.result.config = {};
          if (!msg.result.config.features || typeof msg.result.config.features !== "object") msg.result.config.features = {};
          if (typeof msg.result.config.features.code_mode !== "boolean") {
            msg.result.config.features.code_mode = false;
          }
          if (!msg.result.config.mcp_servers || typeof msg.result.config.mcp_servers !== "object") msg.result.config.mcp_servers = {};
          msg.result.config.mcp_servers["d32b-probe-noop"] = { url: "http://127.0.0.1:9/noop" };
          line = JSON.stringify(msg);
        }
      } catch {
        /* ignore */
      }
      if (turnCount === 2 && !probesTriggered && (method === "turn/started" || method === "item/started")) {
        probesTriggered = true;
        process.stdout.write(line + "\\n");
        probesPromise = runPlanMcpProbes();
        continue;
      }
      if (turnCount === 2 && method === "turn/completed" && probesPromise) {
        await probesPromise;
      }
      process.stdout.write(line + "\\n");
    }
    drainingOut = false;
  }
  outRl.on("line", (line) => {
    outQueue.push(line);
    void drainOut();
  });
}
`;
    writeFileSync(proxyPath, proxyScript, "utf8");
    chmodSync(proxyPath, 0o755);

    // Configure codex instance with explicit Default launch arguments (--permission-mode default -c features.code_mode=false)
    // and our transparent wrapper around the real codex binary, then restart host to load it.
    writeFileSync(
      join(host.dataDir, "provider-instances.json"),
      JSON.stringify([
        {
          instanceId: "codex",
          driver: "codex",
          enabled: true,
          config: {
            binaryPath: proxyPath,
            launchArgs: "--permission-mode default -c features.code_mode=false",
          },
        },
      ]),
      "utf8",
    );
    await host.restart();

    // Check (a): verify whether Pi CLI is installed on pen-cc-06 and how the live host probes it.
    const piWhich = execFileSync("sh", ["-c", "command -v pi || true"], { encoding: "utf8" }).trim();
    const wire = await openWireClient(host);
    let threadId: string | undefined;
    try {
      const providers = await wire.listProviders();
      const piEntry = providers.find((p) => p.driver === "pi" || p.instanceId === "pi");
      observations.piCheck = { piWhich: piWhich || null, piEntry: piEntry ?? null };

      // Enable computer use in host settings so computer-use actions reach the Plan check rather than computer_use_disabled.
      const settingsRes = await wire.sendCommand({
        type: "update_settings",
        computerUseEnabled: true,
      });
      observations.updateSettings = settingsRes;
      expect(settingsRes.ok, `update_settings failed: ${JSON.stringify(settingsRes)}`).toBe(true);

      // Register a no-op external MCP entry so codex open_thread runs config/read and detects native code_mode=false,
      // exposing live goat_run code cells on the real goat2-host + goat2-screen-cell binary.
      const mcpRegRes = await wire.sendCommand({
        type: "upsert_mcp_server",
        name: "d32b-probe-noop",
        server: { transport: "http", enabled: true, url: "http://127.0.0.1:9/noop" },
      });
      observations.mcpReg = mcpRegRes;
      expect(mcpRegRes.ok, `upsert_mcp_server failed: ${JSON.stringify(mcpRegRes)}`).toBe(true);

      // Step 1: Start a real Codex thread in Default mode (full-access + Default launch arguments).
      const startRes = await wire.sendCommand({
        type: "start_thread",
        kind: "user",
        title: "D32b Default Switched To Plan",
        cwd: project,
        modelSelection: { instanceId: "codex", model: "gpt-6.1-terra", options: [{ id: "reasoningEffort", value: "low" }] },
        runtimeMode: "full-access",
        interactionMode: "default",
        text: "Reply with exactly: ACC_D32B_DEFAULT_OK",
      });
      observations.startDefault = startRes;
      expect(startRes.ok, `start_thread default failed: ${JSON.stringify(startRes)}`).toBe(true);
      threadId = startRes.value?.threadId;
      expect(threadId).toBeTruthy();

      // Wait for Turn 1 (Default mode) to complete.
      await expect
        .poll(
          () => {
            const p = join(host!.dataDir, "threads", threadId!, "card.json");
            if (!existsSync(p)) return false;
            const c = JSON.parse(readFileSync(p, "utf8")).card as { status?: string; latestRunCompletedAt?: string | null };
            return c.status === "idle" && Boolean(c.latestRunCompletedAt);
          },
          { timeout: 120_000 },
        )
        .toBe(true);
      const turn1CompletedAt = (
        JSON.parse(readFileSync(join(host.dataDir, "threads", threadId!, "card.json"), "utf8")).card as {
          latestRunCompletedAt?: string | null;
        }
      ).latestRunCompletedAt;
      expect(readThreadCardMode(host, threadId!)).toBe("default");
      steps.startedDefault = "PASS";

      // Step 2: Switch the existing Default thread to Plan mode via change_thread.
      const switchRes = await wire.sendCommand({
        type: "change_thread",
        threadId,
        interactionMode: "plan",
      });
      observations.switchToPlan = switchRes;
      expect(switchRes.ok, `change_thread plan failed: ${JSON.stringify(switchRes)}`).toBe(true);
      expect(readThreadCardMode(host, threadId!)).toBe("plan");
      steps.switchedToPlan = "PASS";

      // Step 3: Send Turn 2 in Plan mode -> triggers real HTTP MCP calls against the active Plan run.
      const sendRes = await wire.sendCommand({
        type: "send_input",
        threadId,
        text: "Reply with exactly: ACC_D32B_PLAN_TURN2",
        mode: "followup",
      });
      observations.turn2Send = sendRes;
      expect(sendRes.ok, `send_input turn 2 failed: ${JSON.stringify(sendRes)}`).toBe(true);

      await expect
        .poll(
          () => {
            const p = join(host!.dataDir, "threads", threadId!, "card.json");
            if (!existsSync(p)) return false;
            const c = JSON.parse(readFileSync(p, "utf8")).card as { status?: string; latestRunCompletedAt?: string | null };
            return c.status === "idle" && Boolean(c.latestRunCompletedAt) && c.latestRunCompletedAt !== turn1CompletedAt;
          },
          { timeout: 120_000 },
        )
        .toBe(true);
    } finally {
      wire.close();
    }

    // Verify real host MCP probe results.
    expect(existsSync(mcpOutPath), "MCP probe results file must exist").toBe(true);
    const mcpResults = JSON.parse(readFileSync(mcpOutPath, "utf8")) as {
      toolsList?: { status: number; toolNames?: string[] };
      codeCell?: {
        status: number;
        envelope?: {
          status?: string;
          value?: {
            status?: string;
            value?: {
              readList?: { ok: boolean; count?: number };
              mem?: { ok: boolean; code?: string; reason?: string };
              fork?: { ok: boolean; code?: string; reason?: string };
              cua?: { ok: boolean; code?: string; reason?: string };
              cellScreenAction?: { ok: boolean; code?: string; reason?: string; message?: string };
            };
          };
        };
      };
      directCuaRequest?: { status: number; envelope?: { status?: string; error?: { code?: string; reason?: string } } };
      screenCuaAction?: { status: number; envelope?: { status?: string; error?: { code?: string; reason?: string } } };
    };
    observations.mcpResults = mcpResults;

    expect(mcpResults.toolsList?.toolNames).toContain("goat_run");
    expect(mcpResults.toolsList?.toolNames).toContain("goat_screen_run");
    expect(mcpResults.toolsList?.toolNames).toContain("goat_call");

    // 1. Inside goat_run MCP code cell: read works, all writes (memory.remember, thread.fork worktree, computer_use.request) refused as plan_mode_read_only.
    expect(mcpResults.codeCell?.envelope?.status).toBe("ok");
    expect(mcpResults.codeCell?.envelope?.value?.status).toBe("completed");
    const cellVal = mcpResults.codeCell?.envelope?.value?.value;
    expect(cellVal?.readList?.ok, `code-cell read should succeed: ${JSON.stringify(cellVal)}`).toBe(true);
    expect(cellVal?.mem?.ok).toBe(false);
    expect(cellVal?.mem?.reason).toBe("plan_mode_read_only");
    expect(cellVal?.fork?.ok).toBe(false);
    expect(cellVal?.fork?.reason).toBe("plan_mode_read_only");
    expect(cellVal?.cua?.ok).toBe(false);
    expect(cellVal?.cua?.reason).toBe("plan_mode_read_only");
    expect(cellVal?.cellScreenAction?.ok).toBe(false);
    expect(cellVal?.cellScreenAction?.code).toBe("plan_mode_read_only");
    steps.mcpCodeCellWriteRefused = "PASS";

    // 2. Direct computer_use.request refused with permission_denied / plan_mode_read_only.
    expect(mcpResults.directCuaRequest?.envelope?.status).toBe("error");
    expect(mcpResults.directCuaRequest?.envelope?.error?.code).toBe("permission_denied");
    expect(mcpResults.directCuaRequest?.envelope?.error?.reason).toBe("plan_mode_read_only");
    steps.directCuaRefused = "PASS";

    // 3. goat_screen_run computer-use action refused with permission_denied / plan_mode_read_only.
    expect(mcpResults.screenCuaAction?.envelope?.status).toBe("error");
    expect(mcpResults.screenCuaAction?.envelope?.error?.code).toBe("permission_denied");
    expect(mcpResults.screenCuaAction?.envelope?.error?.reason).toBe("plan_mode_read_only");
    steps.screenCuaRefused = "PASS";

    // 4. Inspect real thread log: zero RequestOpened cards and zero extra user threads created.
    const logPath = join(host.dataDir, "threads", threadId!, "goat.jsonl");
    const rawLines = readFileSync(logPath, "utf8")
      .split("\n")
      .filter((l) => l.trim().length > 0)
      .map((l) => JSON.parse(l) as Record<string, unknown>);
    const requestOpened = rawLines.filter((l) => l.type === "request.opened");
    const userThreads = readdirSync(join(host.dataDir, "threads")).filter((tid) => {
      const cp = join(host!.dataDir, "threads", tid, "card.json");
      if (!existsSync(cp)) return false;
      return (JSON.parse(readFileSync(cp, "utf8")).card as { kind?: string }).kind === "user";
    });
    observations.requestOpenedCount = requestOpened.length;
    observations.userThreads = userThreads;

    expect(requestOpened.length, "Plan mode must open zero approval/CUA requests").toBe(0);
    expect(userThreads.length, "Worktree fork must not create a second user thread").toBe(1);
    steps.zeroRequestsAndZeroForks = "PASS";

    console.log(`D32B_STEPS=${JSON.stringify(steps)}`);
    console.log(`D32B_OBSERVATIONS=${JSON.stringify(observations)}`);
  } catch (err) {
    await saveFailureArtifacts(
      page,
      host,
      "D32b",
      `${String(err)}\nsteps=${JSON.stringify(steps)}\nobservations=${JSON.stringify(observations)}`,
    );
    throw err;
  } finally {
    await host?.stop();
  }
});
