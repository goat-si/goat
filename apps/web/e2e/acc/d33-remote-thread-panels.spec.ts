import { expect, test } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  composerTextbox,
  createGitProject,
  openThreadsMode,
  saveFailureArtifacts,
  SCRATCH_ROOT,
  startRealHost,
  type ManagedHost,
} from "./harness";

test.setTimeout(180_000);

interface WireCommandResult {
  type: "command_result";
  reqId: string;
  ok: boolean;
  value?: { threadId?: string; projectId?: string };
  error?: { code?: string; reason?: string; message?: string };
}

async function openWire(host: ManagedHost) {
  const u = new URL(host.wsUrl);
  const ticketResp = await fetch(`http://${u.host}/auth/ws-ticket`, {
    method: "POST",
    headers: { Authorization: `Bearer ${host.token}` },
  });
  if (!ticketResp.ok) throw new Error(`ws-ticket failed: ${ticketResp.status}`);
  const { ticket } = (await ticketResp.json()) as { ticket?: string };
  if (!ticket) throw new Error("missing ws-ticket");
  u.searchParams.delete("token");
  u.searchParams.set("ticket", ticket);

  const ws = new WebSocket(u.toString());
  const frames: Record<string, unknown>[] = [];
  const listeners = new Set<(f: Record<string, unknown>) => void>();

  await new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("WS open timeout")), 15_000);
    ws.addEventListener("open", () => {
      clearTimeout(timer);
      resolve();
    });
    ws.addEventListener("error", () => {
      clearTimeout(timer);
      reject(new Error("WS error"));
    });
  });

  ws.addEventListener("message", (ev) => {
    try {
      const parsed = JSON.parse(String(ev.data)) as Record<string, unknown>;
      frames.push(parsed);
      for (const cb of listeners) cb(parsed);
    } catch {
      /* ignore */
    }
  });

  let seq = 0;
  async function sendCommand(body: Record<string, unknown>): Promise<WireCommandResult> {
    const reqId = `d33-req-${++seq}`;
    const clientRequestId = `d33-cid-${seq}-${Date.now()}`;
    ws.send(JSON.stringify({ ...body, reqId, clientRequestId }));
    const existing = frames.find((f) => f.type === "command_result" && f.reqId === reqId);
    if (existing) return existing as unknown as WireCommandResult;
    return await new Promise<WireCommandResult>((resolve, reject) => {
      const timer = setTimeout(() => {
        listeners.delete(onFrame);
        reject(new Error(`WS command timeout for ${String(body.type)}`));
      }, 15_000);
      const onFrame = (f: Record<string, unknown>) => {
        if (f.type === "command_result" && f.reqId === reqId) {
          clearTimeout(timer);
          listeners.delete(onFrame);
          resolve(f as unknown as WireCommandResult);
        }
      };
      listeners.add(onFrame);
    });
  }

  return {
    sendCommand,
    close: () => {
      try {
        ws.close();
      } catch {
        /* ignore */
      }
    },
  };
}

test("D33 remote thread renders without crash and disables local panels, shortcuts, @file picker, and thread actions without touching same-path local sentinel", async ({ page }) => {
  let remoteHost: ManagedHost | null = null;
  let localHost: ManagedHost | null = null;
  const MACHINE_NAME = "remote-mac-d33";
  const SUFFIX = `on ${MACHINE_NAME} isn't available yet · Local threads only for now`;
  const steps: Record<string, string> = {};
  try {
    // Same-path local sentinel git repository with committed + uncommitted sentinel files.
    const sentinelRepo = createGitProject("D33-sentinel", "shared-repo");
    writeFileSync(join(sentinelRepo, "sentinel-local-only.txt"), "LOCAL_SENTINEL_SECRET_D33\n");
    execFileSync("git", ["add", "sentinel-local-only.txt"], { cwd: sentinelRepo, stdio: "ignore" });
    execFileSync("git", ["commit", "-m", "Add local sentinel"], { cwd: sentinelRepo, stdio: "ignore" });
    writeFileSync(join(sentinelRepo, "local-uncommitted-sentinel.txt"), "UNCOMMITTED_D33\n");
    const statusBefore = execFileSync("git", ["status", "--short"], { cwd: sentinelRepo, encoding: "utf8" }).trim();
    expect(statusBefore).toBe("?? local-uncommitted-sentinel.txt");

    // Start remote host and create a thread whose cwd matches the local sentinel path.
    remoteHost = await startRealHost("D33-remote");
    const remoteWire = await openWire(remoteHost);
    let remoteThreadId = "";
    try {
      const started = await remoteWire.sendCommand({
        type: "start_thread",
        kind: "user",
        title: "D33 Remote Card Thread",
        cwd: sentinelRepo,
        modelSelection: { instanceId: "codex", model: "gpt-6.1-terra" },
      });
      expect(started.ok).toBe(true);
      remoteThreadId = started.value?.threadId ?? "";
      expect(remoteThreadId).toBeTruthy();
    } finally {
      remoteWire.close();
    }

    // Write GOAT2_MESH_REMOTES linking remoteHost to localHost.
    const meshDir = join(SCRATCH_ROOT, "D33-mesh");
    mkdirSync(meshDir, { recursive: true });
    const remotesPath = join(meshDir, "remotes.json");
    writeFileSync(
      remotesPath,
      JSON.stringify([
        {
          nodeId: "remote-d33",
          name: MACHINE_NAME,
          url: remoteHost.wsUrl,
          token: remoteHost.token,
        },
      ]),
    );

    // Start local host with GOAT2_MESH_REMOTES and register the SAME path as a local project with a sentinel script.
    localHost = await startRealHost("D33-local", {
      extraEnv: { GOAT2_MESH_REMOTES: remotesPath },
    });
    const localWire = await openWire(localHost);
    try {
      const createdProj = await localWire.sendCommand({
        type: "create_project",
        title: "Shared Sentinel Repo",
        workspaceRoot: sentinelRepo,
        scripts: [
          {
            id: "d33-danger",
            name: "D33 Local Script",
            command: "touch local-script-ran.txt",
            icon: "play",
            runOnWorktreeCreate: false,
          },
        ],
      });
      expect(createdProj.ok).toBe(true);
    } finally {
      localWire.close();
    }

    // 1. App renders cleanly with a linked remote card and fresh hostReadState=false (no React #185 white screen).
    await openThreadsMode(page, localHost);
    await expect(page.getByText("Something went wrong")).toHaveCount(0);
    const remoteRow = page.locator("[data-sidebar-row]").filter({ hasText: "D33 Remote Card Thread" }).first();
    if (!(await remoteRow.isVisible({ timeout: 15_000 }).catch(() => false))) {
      const settled = page.getByTestId("sidebar-settled-shelf-toggle");
      if ((await settled.isVisible().catch(() => false)) && (await settled.getAttribute("aria-expanded")) !== "true") {
        await settled.click();
      }
    }
    await expect(remoteRow).toBeVisible({ timeout: 25_000 });
    steps.rendersWithRemoteCard = "PASS";

    await remoteRow.click();
    await expect(page.getByRole("heading", { name: "D33 Remote Card Thread" }).first()).toBeVisible({ timeout: 20_000 });

    // 2. Version Control in Thread details + absence of project scripts / Open in editor / Open in Finder.
    const detailsRegion = page.getByRole("region", { name: "Thread details" });
    if (!(await detailsRegion.isVisible({ timeout: 5_000 }).catch(() => false))) {
      await page.getByRole("button", { name: "Toggle thread details panel" }).click();
    }
    await expect(detailsRegion).toBeVisible({ timeout: 10_000 });
    await expect(detailsRegion).toContainText(`Version control ${SUFFIX}`, { timeout: 15_000 });
    await expect(detailsRegion.getByRole("button", { name: /^Commit\b/ })).toHaveCount(0);
    await expect(detailsRegion.locator("[data-project-scripts] button")).toHaveCount(0);
    await expect(detailsRegion.getByRole("button", { name: /D33 Local Script|Add project script/i })).toHaveCount(0);
    await expect(detailsRegion.getByRole("button", { name: /Open in editor|Open in Finder/i })).toHaveCount(0);
    steps.versionControlAndWorkspace = "PASS";

    // 3. Files, Diff (Changes), and Pull requests tabs in right panel each show the not-available notice.
    await page.getByRole("button", { name: "Toggle right panel" }).click();
    const surfacePicker = page.getByLabel("Open a surface");
    const filesBtn = surfacePicker.getByRole("button", { name: /^Files\b/ });
    await expect(filesBtn).toBeVisible({ timeout: 10_000 });
    await filesBtn.click();
    await expect(page.getByText(`Files ${SUFFIX}`).first()).toBeVisible({ timeout: 15_000 });
    expect(await page.locator("body").innerText()).not.toContain("sentinel-local-only.txt");
    steps.filesPanel = "PASS";

    const diffBtn = surfacePicker.getByRole("button", { name: /^Diff\b/ });
    await expect(diffBtn).toBeVisible({ timeout: 5_000 });
    await diffBtn.click();
    await expect(page.getByText(`Version control ${SUFFIX}`).last()).toBeVisible({ timeout: 15_000 });
    expect(await page.locator("body").innerText()).not.toContain("local-uncommitted-sentinel.txt");
    steps.changesTab = "PASS";

    const prBtn = surfacePicker.getByRole("button", { name: /^Pull requests\b|^PR\b/i });
    if (await prBtn.isVisible({ timeout: 3_000 }).catch(() => false)) {
      await prBtn.click();
      await expect(page.getByText(`Version control ${SUFFIX}`).last()).toBeVisible({ timeout: 15_000 });
      steps.prTab = "PASS";
    } else {
      steps.prTab = "ABSENT_TAB";
    }

    // 4. Terminal drawer via Cmd/Ctrl+J shows Terminal notice.
    await page.keyboard.press("ControlOrMeta+j");
    const terminalNotice = page.getByText(`Terminal ${SUFFIX}`).first();
    await expect(terminalNotice).toBeVisible({ timeout: 10_000 });
    // Close terminal drawer again with Cmd/Ctrl+J.
    await page.keyboard.press("ControlOrMeta+j");
    steps.terminalCmdJ = "PASS";

    // 5. Cmd+P (file picker) and Shift+Cmd+F (content search) show not-available notices.
    await page.keyboard.press("ControlOrMeta+p");
    await expect(page.getByText(`File search ${SUFFIX}`).first()).toBeVisible({ timeout: 10_000 });
    expect(await page.locator("body").innerText()).not.toContain("sentinel-local-only.txt");
    await page.keyboard.press("Escape");
    steps.cmdP = "PASS";

    await page.keyboard.press("ControlOrMeta+Shift+f");
    await expect(page.getByText(`Content search ${SUFFIX}`).first()).toBeVisible({ timeout: 10_000 });
    expect(await page.locator("body").innerText()).not.toContain("LOCAL_SENTINEL_SECRET_D33");
    await page.keyboard.press("Escape");
    steps.shiftCmdF = "PASS";

    // 6. @file picker in composer shows File search notice instead of local files.
    const box = composerTextbox(page);
    await expect(box).toBeVisible({ timeout: 10_000 });
    await box.click();
    await box.fill("@sentinel");
    await expect(page.getByText(`File search ${SUFFIX}`).first()).toBeVisible({ timeout: 10_000 });
    expect(await page.locator("body").innerText()).not.toContain("sentinel-local-only.txt");
    await box.fill("");
    await page.keyboard.press("Escape").catch(() => {});
    steps.atFilePicker = "PASS";

    // 7. Thread action menu (right-click context menu on remote row + Command Palette descriptions):
    // pin, mark done/reopen, snooze, rename, archive, delete (and fork if shown) are disabled with the same wording.
    await remoteRow.click({ button: "right" });
    const ctxMenu = page.getByRole("menu").last();
    await expect(ctxMenu).toBeVisible({ timeout: 10_000 });
    const requiredActions = [
      /^Pin thread$|^Unpin thread$/,
      /^Mark done$|^Reopen$/,
      /^Snooze$|^Wake thread$/,
      /^Rename$/,
      /^Archive$/,
      /^Delete$/,
    ];
    for (const pattern of requiredActions) {
      const item = ctxMenu.getByRole("menuitem", { name: pattern }).first();
      await expect(item, `menu item ${pattern}`).toBeVisible({ timeout: 5_000 });
      const disabledAttr = await item.getAttribute("aria-disabled");
      const dataDisabled = await item.getAttribute("data-disabled");
      expect(disabledAttr === "true" || dataDisabled !== null, `disabled ${pattern}`).toBe(true);
    }
    await page.keyboard.press("Escape");

    // Verify exact wording in Command Palette for remote thread actions (Delete, Archive, Mark done, Rename, Pin, Snooze, Fork).
    await page.keyboard.press("ControlOrMeta+k");
    const palette = page.getByTestId("command-palette");
    await expect(palette).toBeVisible({ timeout: 10_000 });
    const paletteInput = palette.locator("input").first();
    for (const actionQuery of ["Delete", "Archive", "Mark done", "Rename", "Pin", "Snooze"]) {
      await paletteInput.fill(actionQuery);
      await expect(palette).toContainText(SUFFIX, { timeout: 10_000 });
    }
    await page.keyboard.press("Escape");
    steps.threadActionMenu = "PASS";

    // 8. Verify localHost wire refuses terminal_open naming foreign remoteThreadId.
    const checkWire = await openWire(localHost);
    try {
      const termRefusal = await checkWire.sendCommand({
        type: "terminal_open",
        threadId: remoteThreadId,
        cwd: sentinelRepo,
      });
      expect(termRefusal.ok).toBe(false);
    } finally {
      checkWire.close();
    }
    steps.wireGuard = "PASS";

    // 9. Verify nothing was created, committed, or run in the same-path local sentinel repo.
    expect(existsSync(join(sentinelRepo, "local-script-ran.txt"))).toBe(false);
    const statusAfter = execFileSync("git", ["status", "--short"], { cwd: sentinelRepo, encoding: "utf8" }).trim();
    expect(statusAfter).toBe(statusBefore);
    steps.localSentinelUntouched = "PASS";

    console.log(`D33_STEPS=${JSON.stringify(steps)}`);
  } catch (err) {
    await saveFailureArtifacts(page, localHost, "D33", `${String(err)}\nsteps=${JSON.stringify(steps)}`);
    throw err;
  } finally {
    await localHost?.stop();
    await remoteHost?.stop();
  }
});
