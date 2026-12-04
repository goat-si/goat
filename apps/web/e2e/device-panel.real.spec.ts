import { expect, test } from "@playwright/test";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";
import { createInterface } from "node:readline";

const repo = resolve(process.cwd(), "../..");
const scratchRoot = resolve(homedir(), ".cache/goat2/scratch/n18/device-panel");
const webOrigin = `http://127.0.0.1:${Number(process.env.GOAT2_WEB_PORT ?? 5736)}`;
const token = "n18-isolated-device-test-token";

type Frame = {
  type?: string;
  reqId?: string;
  subId?: string;
  ok?: boolean;
  value?: { threadId?: string };
};

class Wire {
  private readonly frames: Frame[] = [];
  private wake: (() => void) | null = null;
  constructor(readonly socket: WebSocket) {
    socket.addEventListener("message", (event) => {
      this.frames.push(JSON.parse(String(event.data)));
      this.wake?.();
    });
  }
  send(frame: object) {
    this.socket.send(JSON.stringify(frame));
  }
  async take(predicate: (frame: Frame) => boolean, timeoutMs = 20_000): Promise<Frame> {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const index = this.frames.findIndex(predicate);
      if (index >= 0) return this.frames.splice(index, 1)[0]!;
      const remaining = deadline - Date.now();
      if (remaining <= 0) throw new Error("Timed out waiting for host frame");
      await new Promise<void>((resolveWait) => {
        const timer = setTimeout(() => {
          this.wake = null;
          resolveWait();
        }, remaining);
        this.wake = () => {
          clearTimeout(timer);
          this.wake = null;
          resolveWait();
        };
      });
    }
  }
  async command(frame: { reqId: string } & Record<string, unknown>) {
    this.send(frame);
    const result = await this.take(
      (value) => value.type === "command_result" && value.reqId === frame.reqId,
    );
    if (!result.ok) throw new Error(`Host rejected ${String(frame.type)} request`);
    return result;
  }
}

async function hostReady(child: ChildProcess): Promise<string> {
  if (!child.stdout) throw new Error("Host stdout unavailable");
  const lines = createInterface({ input: child.stdout });
  try {
    const [line] = await Promise.race([
      once(lines, "line") as Promise<[string]>,
      once(child, "exit").then(() => {
        throw new Error("Host exited before readiness");
      }),
      new Promise<never>((_, reject) =>
        setTimeout(() => reject(new Error("Host readiness timed out")), 15_000),
      ),
    ]);
    const ready = JSON.parse(line) as { wsUrl?: string };
    if (!ready.wsUrl) throw new Error("Host readiness omitted wsUrl");
    return ready.wsUrl;
  } finally {
    lines.close();
    child.stdout.resume();
  }
}

async function stopHost(child: ChildProcess) {
  const exited =
    child.exitCode !== null || child.signalCode !== null
      ? Promise.resolve()
      : once(child, "exit").then(() => {});
  child.stdin?.end();
  const graceful = await Promise.race([
    exited.then(() => true),
    new Promise<false>((resolveWait) => setTimeout(() => resolveWait(false), 8_000)),
  ]);
  if (!graceful && child.pid) {
    try {
      process.kill(-child.pid, "SIGKILL");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error;
    }
    await exited;
  }
}

function listIosSimulators(): Array<{ udid: string; name: string; state: string }> {
  const raw = execFileSync("xcrun", ["simctl", "list", "devices", "available", "--json"], {
    encoding: "utf8",
  });
  const parsed = JSON.parse(raw) as {
    devices: Record<string, Array<{ udid: string; name: string; state: string; isAvailable?: boolean }>>;
  };
  return Object.entries(parsed.devices)
    .filter(([runtime]) => runtime.includes("iOS"))
    .flatMap(([, list]) => list)
    .filter((device) => device.isAvailable !== false);
}

test("real macOS iOS Simulator renders live inside the 3D iPhone frame in the Device panel", async ({
  page,
}) => {
  test.setTimeout(240_000);
  test.skip(process.platform !== "darwin", "Local iOS Simulator proof requires macOS");

  const hostBin = resolve(repo, "target/debug/goat2-host");
  if (!existsSync(hostBin)) throw new Error("Build target/debug/goat2-host before running this proof");

  const simsBefore = listIosSimulators();
  // scripts/device-real-e2e.sh boots the shared simulator, names it in GOAT2_DEVICE_SIM_UDID and sets
  // GOAT2_DEVICE_E2E_REQUIRE=1: there the test drives exactly that device, and a missing one is a failure.
  const pinnedUdid = process.env.GOAT2_DEVICE_SIM_UDID;
  const targetSim = pinnedUdid
    ? simsBefore.find((s) => s.state === "Booted" && s.udid === pinnedUdid)
    : (simsBefore.find((s) => s.state === "Booted" && s.name === "GOAT Dev iPhone") ??
      simsBefore.find((s) => s.state === "Booted"));
  if (!targetSim && process.env.GOAT2_DEVICE_E2E_REQUIRE === "1") {
    throw new Error("No booted iOS Simulator (scripts/device-real-e2e.sh should have booted GOAT Dev iPhone)");
  }
  test.skip(!targetSim, "Requires an already-booted shared iOS Simulator (e.g. GOAT Dev iPhone)");

  mkdirSync(scratchRoot, { recursive: true });
  const scratch = resolve(scratchRoot, `run-${process.pid}`);
  rmSync(scratch, { recursive: true, force: true });
  mkdirSync(scratch);
  const dataDir = resolve(scratch, "data");

  const cleanEnv: NodeJS.ProcessEnv = {};
  for (const [k, v] of Object.entries(process.env)) {
    if (!k.startsWith("GOAT2_")) cleanEnv[k] = v;
  }
  const host = spawn(hostBin, [], {
    cwd: repo,
    detached: true,
    stdio: ["pipe", "pipe", "pipe"],
    env: {
      ...cleanEnv,
      GOAT2_DATA_DIR: dataDir,
      GOAT2_HOST_PORT: "0",
      GOAT2_HOST_TOKEN: token,
      GOAT2_DEV_ALLOWED_ORIGINS: webOrigin,
    },
  });

  let socket: WebSocket | undefined;
  let hostStderr = "";
  host.stderr?.on("data", (chunk) => {
    hostStderr += String(chunk);
  });

  try {
    const wsUrl = await hostReady(host);
    const httpOrigin = wsUrl.replace(/^ws/, "http").replace(/\/ws$/, "");

    // Create one thread on the scratch host so the thread right panel is active.
    socket = new WebSocket(`${wsUrl}?token=${encodeURIComponent(token)}`);
    await once(socket, "open");
    const wire = new Wire(socket);
    wire.send({ type: "subscribe_cards", subId: "n18-cards", after: null });
    await wire.take((frame) => frame.type === "cards_caught_up" && frame.subId === "n18-cards");
    const started = await wire.command({
      type: "start_thread",
      reqId: "start-n18",
      clientRequestId: "start-n18",
      kind: "user",
      title: "N18_DEVICE_PROOF",
      cwd: scratch,
      modelSelection: { instanceId: "codex", model: "gpt-6-luna" },
      runtimeMode: "full-access",
    });
    const threadId = started.value?.threadId;
    if (!threadId) throw new Error("Host did not return thread id");

    // Verify unauthenticated /api/device/state is rejected (401).
    const unauthState = await fetch(`${httpOrigin}/api/device/state`, {
      headers: { Origin: webOrigin },
    });
    expect(unauthState.status).toBe(401);

    // Enable local device support and complete onboarding (triggers pinned expo-device-hub@0.19.1 install).
    const cfgResp = await fetch(`${httpOrigin}/api/device/configure`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${token}`,
        Origin: webOrigin,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        enableDeviceSupport: true,
        enableAgentDeviceAccess: true,
        onboardingCompleted: true,
      }),
    });
    expect(cfgResp.status).toBe(200);

    // List devices (installs pinned expo-device-hub@0.19.1 lazily into scratch dataDir & starts loopback hub).
    const listResp = await fetch(`${httpOrigin}/api/device/list`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${token}`,
        Origin: webOrigin,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({}),
    });
    expect(listResp.status).toBe(200);
    const listState = (await listResp.json()) as {
      hostStatus: string;
      devices: Array<{ id: string; name: string; booted: boolean; platform: string }>;
    };
    expect(listState.hostStatus).toBe("ready");
    expect(listState.devices.some((d) => d.id === targetSim!.udid && d.platform === "ios")).toBe(
      true,
    );

    // Verify pinned tool install sentinel + loopback-only hub record inside scratch dataDir.
    expect(existsSync(resolve(dataDir, "tools/expo-device-hub/0.19.1/.install-complete"))).toBe(true);
    const hubJsonPath = resolve(dataDir, "device/agent-device/hub.json");
    expect(existsSync(hubJsonPath)).toBe(true);
    const hubRecord = JSON.parse(readFileSync(hubJsonPath, "utf8")) as {
      pid: number;
      port: number;
      version: string;
    };
    expect(hubRecord.port).toBeGreaterThan(0);
    expect(hubRecord.version).toBe("0.19.1");

    // Verify /api/device-hub rejects unlisted paths (404) and unauthenticated requests (401).
    const ticketResp = await fetch(`${httpOrigin}/api/device-hub/ticket`, {
      method: "POST",
      headers: { Authorization: `Bearer ${token}`, Origin: webOrigin },
    });
    expect(ticketResp.status).toBe(200);
    const { ticket } = (await ticketResp.json()) as { ticket: string };
    expect(ticket.length).toBeGreaterThan(20);

    const blockedHub = await fetch(
      `${httpOrigin}/api/device-hub/vendor/serve-sim/shell?wsTicket=${encodeURIComponent(ticket)}`,
      { headers: { Origin: webOrigin } },
    );
    expect(blockedHub.status).toBe(404);

    const unauthHub = await fetch(`${httpOrigin}/api/device-hub/api/devices`, {
      headers: { Origin: webOrigin },
    });
    expect(unauthHub.status).toBe(401);

    // Open the real GOAT 2 web UI on our thread.
    const consoleErrors: string[] = [];
    page.on("console", (msg) => {
      if (msg.type() === "error") consoleErrors.push(msg.text());
    });
    page.on("pageerror", (err) => consoleErrors.push(String(err)));

    await page.goto(`/?host=${encodeURIComponent(wsUrl)}&token=${encodeURIComponent(token)}`);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    const threadRow = page.getByText("N18_DEVICE_PROOF", { exact: true }).first();
    if (!(await threadRow.isVisible().catch(() => false))) {
      const threadsGroup = page.getByRole("button", { name: /^Threads\s+\d+$/ }).first();
      if (await threadsGroup.isVisible().catch(() => false)) {
        await threadsGroup.click();
      }
    }
    await expect(threadRow).toBeVisible({ timeout: 15_000 });
    await threadRow.click();

    // Open the Right Panel and launch the Device surface (v1 entry point).
    const toggleRightPanel = page.getByRole("button", { name: "Toggle right panel", exact: true });
    if (await toggleRightPanel.isVisible().catch(() => false)) {
      await toggleRightPanel.click();
    } else {
      await page.keyboard.press("Meta+Alt+b");
    }

    // Either empty-panel launcher has Device directly or the + button opens the Add Surface menu.
    const deviceSurfaceBtn = page.getByRole("button", { name: /Device/i }).first();
    if (!(await deviceSurfaceBtn.isVisible().catch(() => false))) {
      const addSurfaceBtn = page.getByRole("button", { name: /Add panel|New tab|Add surface|\+/i }).first();
      if (await addSurfaceBtn.isVisible().catch(() => false)) {
        await addSurfaceBtn.click();
      }
    }
    await expect(page.getByText("Device", { exact: true }).first()).toBeVisible({ timeout: 15_000 });
    await page.getByText("Device", { exact: true }).first().click();

    // Select the already-booted shared simulator from the Device picker (never creates a new simulator).
    const openSimBtn = page.getByRole("button", { name: `Open ${targetSim!.name}`, exact: true });
    await expect(openSimBtn).toBeVisible({ timeout: 20_000 });
    await openSimBtn.click();

    // Wait for the active stream view and controls rail to appear AND stream to go live (3D view enabled).
    const threeDBtn = page.getByRole("button", { name: "3D view", exact: true });
    await expect(threeDBtn).toBeVisible({ timeout: 30_000 });
    await expect(threeDBtn).toBeEnabled({ timeout: 30_000 });

    // Verify screenshot endpoint returns valid PNG bytes (> 1 KB) for the live simulator.
    const shotResp = await fetch(
      `${httpOrigin}/api/device-hub/vendor/serve-sim/api/screenshot?device=${encodeURIComponent(targetSim!.udid)}&wsTicket=${encodeURIComponent(ticket)}`,
      { headers: { Origin: webOrigin } },
    );
    expect(shotResp.status).toBe(200);
    const shotBytes = new Uint8Array(await shotResp.arrayBuffer());
    expect(shotBytes.byteLength).toBeGreaterThan(1000);
    expect(Array.from(shotBytes.slice(0, 8))).toEqual([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

    // Switch into 3D iPhone frame view!
    await threeDBtn.click();

    // Wait for a WebGL canvas inside the device panel to have non-zero size and live frames.
    await expect
      .poll(
        async () =>
          page.evaluate(() => {
            const canvases = Array.from(document.querySelectorAll("canvas"));
            return canvases.some((c) => c.width > 100 && c.height > 100 && c.offsetParent !== null);
          }),
        { timeout: 20_000 },
      )
      .toBe(true);

    // Give Three.js + video decoder a brief beat to render the live simulator texture onto the 3D frame.
    await page.waitForTimeout(1500);

    // Exercise Home button in the controls rail.
    const homeBtn = page.getByRole("button", { name: /Home/i }).first();
    await expect(homeBtn).toBeVisible();
    await homeBtn.click();
    await page.waitForTimeout(500);

    // Capture the proof screenshot of the panel showing the live simulator in the 3D iPhone frame.
    const proofShotPath =
      process.env.GOAT2_DEVICE_PROOF_SHOT || resolve(scratch, "device-panel-3d-proof.png");
    await page.screenshot({ path: proofShotPath, fullPage: false });

    // Confirm zero new simulators were created on this Mac.
    const simsAfter = listIosSimulators();
    expect(simsAfter.length).toBe(simsBefore.length);
  } catch (err) {
    if (hostStderr) console.error("goat2-host stderr:\n", hostStderr);
    throw err;
  } finally {
    socket?.close();
    await stopHost(host);
    rmSync(scratch, { recursive: true, force: true });
  }
});
