// Real proof for Settings › Devices (lane goat2_device_settings_page). macOS only, opt-in, run through
// scripts/device-real-e2e.sh (it boots the shared "GOAT Dev iPhone", never creates a simulator, and shuts every
// simulator down at the end). A person turns device support and agent device access on from the Settings page in
// the real web UI against a scratch goat2-host; then an agent thread (a scripted codex app-server standing in for
// the model, calling the host's real /mcp endpoint with the thread's own token, as Codex does) runs device.list and
// device.open on that simulator, and the thread's Device tab shows it.
import { expect, test, type Page } from "@playwright/test";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";
import { createInterface } from "node:readline";

const repo = resolve(process.cwd(), "../..");
const scratchRoot = resolve(homedir(), ".cache/goat2/scratch/device_settings_page");
const webOrigin = `http://127.0.0.1:${Number(process.env.GOAT2_WEB_PORT ?? 5736)}`;
const token = "device-settings-isolated-test-token";
const transcript = resolve(repo, "crates/goat2-engine-codex/tests/fixtures/codex-0.167.0/basic.json");

type Frame = { type?: string; reqId?: string; subId?: string; ok?: boolean; value?: Record<string, unknown> };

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
        const timer = setTimeout(() => { this.wake = null; resolveWait(); }, remaining);
        this.wake = () => { clearTimeout(timer); this.wake = null; resolveWait(); };
      });
    }
  }
  async command(frame: { reqId: string } & Record<string, unknown>) {
    this.send(frame);
    const result = await this.take((value) => value.type === "command_result" && value.reqId === frame.reqId);
    if (!result.ok) throw new Error(`Host rejected ${String(frame.type)}: ${JSON.stringify(result)}`);
    return result;
  }
}

async function hostReady(child: ChildProcess): Promise<string> {
  if (!child.stdout) throw new Error("Host stdout unavailable");
  const lines = createInterface({ input: child.stdout });
  try {
    const [line] = await Promise.race([
      once(lines, "line") as Promise<[string]>,
      once(child, "exit").then(() => { throw new Error("Host exited before readiness"); }),
      new Promise<never>((_, reject) => setTimeout(() => reject(new Error("Host readiness timed out")), 15_000)),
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
  const exited = child.exitCode !== null || child.signalCode !== null ? Promise.resolve() : once(child, "exit").then(() => {});
  child.stdin?.end();
  const graceful = await Promise.race([exited.then(() => true), new Promise<false>((r) => setTimeout(() => r(false), 8_000))]);
  if (!graceful && child.pid) {
    try { process.kill(-child.pid, "SIGKILL"); } catch (error) { if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error; }
    await exited;
  }
}

function listIosSimulators(): Array<{ udid: string; name: string; state: string }> {
  const raw = execFileSync("xcrun", ["simctl", "list", "devices", "available", "--json"], { encoding: "utf8" });
  const parsed = JSON.parse(raw) as { devices: Record<string, Array<{ udid: string; name: string; state: string }>> };
  return Object.entries(parsed.devices).filter(([runtime]) => runtime.includes("iOS")).flatMap(([, list]) => list);
}

/** A codex app-server that answers from the recorded 0.167.0 transcript and, on each turn, calls the GOAT MCP server
 * GOAT handed it in thread/start (mcp_servers.goat: url + the thread's bearer token) the way Codex calls a tool. */
function writeAgent(path: string, calls: string, udid: string) {
  writeFileSync(
    path,
    `#!/usr/bin/env node
const fs = require("node:fs");
const readline = require("node:readline");
if (process.argv.includes("--version")) { process.stdout.write("codex-cli 0.167.0\\n"); process.exit(0); }
const entries = JSON.parse(fs.readFileSync(${JSON.stringify(transcript)}, "utf8")).entries;
const out = (frame, id) => process.stdout.write(JSON.stringify(id === undefined ? frame : { ...frame, id }) + "\\n");
let mcp = null;
let seq = 0;
async function goatCall(path, args) {
  const res = await fetch(mcp.url, {
    method: "POST",
    headers: { ...mcp.http_headers, "Content-Type": "application/json", Accept: "application/json, text/event-stream" },
    body: JSON.stringify({ jsonrpc: "2.0", id: ++seq, method: "tools/call", params: { name: "goat_call", arguments: { path, args } } }),
  });
  const body = await res.json();
  const text = body.result && body.result.content && body.result.content[0] ? body.result.content[0].text : JSON.stringify(body);
  let parsed; try { parsed = JSON.parse(text); } catch { parsed = { raw: text }; }
  fs.appendFileSync(${JSON.stringify(calls)}, JSON.stringify({ path, status: res.status, result: parsed }) + "\\n");
  return parsed;
}
readline.createInterface({ input: process.stdin }).on("line", async (line) => {
  const frame = JSON.parse(line);
  if (frame.method === "initialize") out(entries[1].frame, frame.id);
  else if (frame.method === "thread/start" || frame.method === "thread/resume") {
    const config = (frame.params && frame.params.config) || {};
    if (config["mcp_servers.goat"]) mcp = config["mcp_servers.goat"];
    out(entries[4].frame, frame.id); out(entries[5].frame);
  } else if (frame.method === "config/read") out(entries[7].frame, frame.id);
  else if (frame.method === "turn/start") {
    out(entries[9].frame, frame.id);
    try {
      if (!mcp) throw new Error("no GOAT MCP server in thread/start");
      await goatCall("device.list", {});
      await goatCall("device.open", { deviceId: ${JSON.stringify(udid)}, platform: "ios", clientRequestId: "device-settings-proof-open" });
    } catch (error) {
      fs.appendFileSync(${JSON.stringify(calls)}, JSON.stringify({ error: String(error) }) + "\\n");
    }
    for (const entry of entries.slice(10, 23)) out(entry.frame);
  }
});
`,
    { mode: 0o755 },
  );
}

async function openDevicesSettings(page: Page) {
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
  await page.locator("[data-settings-nav]").getByRole("button", { name: "Devices", exact: true }).click();
  await expect(page.locator('[data-settings-page="devices"]')).toBeVisible();
}

test("a person turns device access on in Settings › Devices, then an agent lists and opens GOAT Dev iPhone", async ({ page }) => {
  test.setTimeout(300_000);
  test.skip(process.platform !== "darwin", "Local iOS Simulator proof requires macOS");
  const hostBin = resolve(repo, "target/debug/goat2-host");
  if (!existsSync(hostBin)) throw new Error("Build target/debug/goat2-host before running this proof");

  const simsBefore = listIosSimulators();
  const pinnedUdid = process.env.GOAT2_DEVICE_SIM_UDID;
  const targetSim = simsBefore.find((s) => s.state === "Booted" && (pinnedUdid ? s.udid === pinnedUdid : s.name === "GOAT Dev iPhone"));
  if (!targetSim && process.env.GOAT2_DEVICE_E2E_REQUIRE === "1") throw new Error("GOAT Dev iPhone is not booted");
  test.skip(!targetSim, "Requires the booted shared GOAT Dev iPhone (scripts/device-real-e2e.sh)");

  mkdirSync(scratchRoot, { recursive: true });
  const shots = resolve(scratchRoot, "shots");
  mkdirSync(shots, { recursive: true });
  const scratch = resolve(scratchRoot, `run-${process.pid}`);
  rmSync(scratch, { recursive: true, force: true });
  mkdirSync(resolve(scratch, "project"), { recursive: true });
  const calls = resolve(scratch, "agent-calls.ndjson");
  const agent = resolve(scratch, "agent-codex.cjs");
  writeAgent(agent, calls, targetSim!.udid);

  const cleanEnv: NodeJS.ProcessEnv = {};
  for (const [k, v] of Object.entries(process.env)) if (!k.startsWith("GOAT2_")) cleanEnv[k] = v;
  const host = spawn(hostBin, [], {
    cwd: repo,
    detached: true,
    stdio: ["pipe", "pipe", "pipe"],
    env: {
      ...cleanEnv,
      GOAT2_DATA_DIR: resolve(scratch, "data"),
      GOAT2_HOST_PORT: "0",
      GOAT2_HOST_TOKEN: token,
      GOAT2_DEV_ALLOWED_ORIGINS: webOrigin,
      GOAT2_ENGINE: "codex",
      GOAT2_CODEX_BIN: agent,
      GOAT2_SHELL_PROBE: "0",
    },
  });
  let hostStderr = "";
  host.stderr?.on("data", (chunk) => { hostStderr += String(chunk); });
  let socket: WebSocket | undefined;
  try {
    const wsUrl = await hostReady(host);
    socket = new WebSocket(`${wsUrl}?token=${encodeURIComponent(token)}`);
    await once(socket, "open");
    const wire = new Wire(socket);
    wire.send({ type: "subscribe_cards", subId: "cards", after: null });
    await wire.take((frame) => frame.type === "cards_caught_up" && frame.subId === "cards");
    const created = await wire.command({
      type: "create_project", reqId: "project", clientRequestId: "project", title: "Device proof",
      workspaceRoot: resolve(scratch, "project"),
    });
    const projectId = String((created.value?.projectCreated as { id?: string } | undefined)?.id ?? "");
    expect(projectId).not.toBe("");
    const started = await wire.command({
      type: "start_thread", reqId: "start", clientRequestId: "start", kind: "user", title: "DEVICE_SETTINGS_PROOF",
      projectId, modelSelection: { instanceId: "codex", model: "gpt-6-luna" }, runtimeMode: "full-access",
    });
    const threadId = String(started.value?.threadId ?? "");
    expect(threadId).not.toBe("");

    await page.goto(`/?host=${encodeURIComponent(wsUrl)}&token=${encodeURIComponent(token)}`);
    await openDevicesSettings(page);
    const support = page.getByRole("switch", { name: "Device support", exact: true });
    const agentAccess = page.getByRole("switch", { name: "Agent device access", exact: true });
    await expect(support).not.toBeChecked();
    await expect(agentAccess).toBeDisabled();
    await page.screenshot({ path: resolve(shots, "1-settings-devices-off.png") });

    await support.click();
    await expect(support).toBeChecked({ timeout: 120_000 });
    await expect(page.getByText("Device hub is ready.")).toBeVisible({ timeout: 180_000 });
    await expect(agentAccess).toBeEnabled();
    await agentAccess.click();
    await expect(agentAccess).toBeChecked({ timeout: 60_000 });
    await expect(page.getByText("Agent tools are ready.")).toBeVisible({ timeout: 180_000 });
    await expect(agentAccess).toBeChecked();
    await page.screenshot({ path: resolve(shots, "2-settings-devices-on.png") });

    // The person goes to the thread; the agent's device.open opens its Device tab there (agentOpenedDevices).
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    const threadRow = page.getByText("DEVICE_SETTINGS_PROOF", { exact: true }).first();
    if (!(await threadRow.isVisible().catch(() => false))) {
      const group = page.getByRole("button", { name: /^Threads\s+\d+$/ }).first();
      if (await group.isVisible().catch(() => false)) await group.click();
    }
    await expect(threadRow).toBeVisible({ timeout: 15_000 });
    await threadRow.click();

    await wire.command({ type: "send_input", reqId: "go", clientRequestId: "go", threadId, text: "Open GOAT Dev iPhone in the Device panel.", mode: "followup" });
    await expect.poll(() => (existsSync(calls) ? readFileSync(calls, "utf8").trim().split("\n").length : 0), { timeout: 180_000 }).toBeGreaterThanOrEqual(2);
    const results = readFileSync(calls, "utf8").trim().split("\n").map((l) => JSON.parse(l) as { path?: string; error?: string; result?: Record<string, unknown> });
    console.log("agent calls:", JSON.stringify(results).slice(0, 2000));
    expect(results.find((r) => r.error)).toBeUndefined();
    const listed = results.find((r) => r.path === "device.list")!.result!;
    expect(listed.status).toBe("ok");
    expect(JSON.stringify(listed.value)).toContain(targetSim!.udid);
    const opened = results.find((r) => r.path === "device.open")!.result!;
    expect(opened.status).toBe("ok");

    const threeD = page.getByRole("button", { name: "3D view", exact: true });
    await expect(threeD).toBeVisible({ timeout: 60_000 });
    await expect(threeD).toBeEnabled({ timeout: 60_000 });
    await page.waitForTimeout(2_000);
    await page.screenshot({ path: resolve(shots, "3-agent-opened-device-tab.png") });
    expect(listIosSimulators().length).toBe(simsBefore.length);
  } catch (err) {
    if (hostStderr) console.error("goat2-host stderr (tail):\n", hostStderr.slice(-4000));
    throw err;
  } finally {
    socket?.close();
    await stopHost(host);
    rmSync(scratch, { recursive: true, force: true });
  }
});
