import "../packages/shared/src/testing/gitEnv.setup.ts";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import fs from "node:fs/promises";
import path from "node:path";
import { chromium, expect } from "../apps/web/node_modules/@playwright/test/index.mjs";
import { fileURLToPath } from "node:url";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const hostBin = process.env.GOAT2_REAL_HOST_BIN ?? path.join(repo, "target/debug/goat2-host");
const root = path.join(process.env.HOME, ".cache/goat2/scratch/df1/playwright", `real-host-${process.pid}`);
await fs.mkdir(root, { recursive: false });
const dataDir = path.join(root, "data");
const gitDir = path.join(root, "git-project");
const evidence = path.join(process.env.HOME, ".cache/goat2/scratch/df1/finding27-after");
const plainDir = path.join(root, "plain-project");
await fs.mkdir(plainDir, { recursive: true });
await fs.mkdir(gitDir, { recursive: true });
await fs.mkdir(evidence, { recursive: true });
async function run(command, args) {
  const child = spawn(command, args, { stdio: "ignore" });
  child.once("error", () => {});
  const [code] = await once(child, "exit");
  assert.equal(code, 0, command + " failed");
}
await run("git", ["init", "-b", "main", gitDir]);
await fs.writeFile(path.join(gitDir, "README.md"), "DF2 Finding 3\n");
await run("git", ["-C", gitDir, "add", "README.md"]);
await run("git", ["-C", gitDir, "-c", "user.name=DF2", "-c", "user.email=df2@example.invalid", "commit", "-m", "init"]);

const children = [];
let browser;
let page;
function watch(child) { children.push(child); return child; }
async function stopChild(child) {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  if (child.stdin && !child.stdin.destroyed) child.stdin.end();
  const timer = setTimeout(() => child.kill("SIGTERM"), 5000);
  await once(child, "exit").catch(() => {});
  clearTimeout(timer);
}
async function waitHttp(url) {
  const deadline = Date.now() + 30000;
  let last;
  while (Date.now() < deadline) {
    try { const response = await fetch(url); if (response.ok) return; last = new Error("HTTP " + response.status); }
    catch (error) { last = error; }
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  throw last ?? new Error("server readiness timed out");
}
async function startHost() {
  const child = watch(spawn(hostBin, ["--data-dir", dataDir], {
    stdio: ["pipe", "pipe", "pipe"],
    env: { PATH: process.env.PATH ?? "", HOME: process.env.HOME ?? "", USER: process.env.USER ?? "", LANG: process.env.LANG ?? "", GOAT2_ENGINE: "fake", GOAT2_SHELL_PROBE: "0" },
  }));
  const stdoutChunks = [];
  const stderrChunks = [];
  child.stderr.on("data", chunk => { stderrChunks.push(chunk.toString()); });
  const ready = new Promise((resolve, reject) => {
    let settled = false;
    const timer = setTimeout(() => { settled = true; reject(new Error("host ready timeout: " + stderrChunks.join("").slice(-1000))); }, 90000);
    child.stdout.on("data", chunk => {
      if (settled) return;
      stdoutChunks.push(chunk.toString());
      const line = stdoutChunks.join("").split("\n").find(value => value.trim().startsWith("{"));
      if (!line) return;
      try { const parsed = JSON.parse(line); settled = true; clearTimeout(timer); resolve(parsed); } catch {}
    });
    child.once("exit", code => { if (settled) return; settled = true; clearTimeout(timer); reject(new Error("host exited before ready: " + code + " " + stderrChunks.join("").slice(-1000))); });
  });
  const value = await ready;
  const record = JSON.parse(await fs.readFile(path.join(dataDir, "host.json"), "utf8"));
  assert.equal(typeof record.token, "string");
  return { wsUrl: value.wsUrl, token: record.token };
}
try {
  const config = await startHost();
  console.log("host websocket", config.wsUrl);
  const webPort = 5733;
  watch(spawn(path.join(repo, "apps/web/node_modules/.bin/vite"), ["--host", "127.0.0.1", "--port", String(webPort), "--strictPort"], { cwd: path.join(repo, "apps/web"), stdio: ["pipe", "ignore", "pipe"] }));
  await waitHttp("http://127.0.0.1:" + webPort + "/");
  browser = await chromium.launch({ headless: true, ...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH ? { executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH } : {}) });
  const context = await browser.newContext({ viewport: { width: 1440, height: 1000 } });
  page = await context.newPage();
  page.on("pageerror", error => console.log("pageerror", error.message));
  page.on("console", message => { if (message.type() === "error" || message.type() === "warning") console.log("browser", message.type(), message.text().slice(0, 500)); });
  await page.addInitScript(value => {
    window.goat2Host = value;
    // FakeEngine's probe is unsupported, so provide its catalog to the UI; all project,
    // thread, workspace and card traffic still goes to the real host.
    const NativeWebSocket = window.WebSocket;
    let fleetSocket, fleetFrame;
    window.__df1TwoMachines = () => {
      if (!fleetSocket || !fleetFrame) throw new Error("real fleet frame not received");
      const frame = structuredClone(fleetFrame);
      const local = frame.snapshot.machines[0];
      if (!local) throw new Error("real fleet missing local machine");
      const remote = structuredClone(local);
      remote.status.machine = { ...remote.status.machine, nodeId: "df1-test-remote", name: "Remote test machine" };
      remote.isLocal = false;
      frame.snapshot.localMachineId = local.status.machine.nodeId;
      frame.snapshot.machines.push(remote);
      const replacement = new MessageEvent("message", { data: JSON.stringify(frame) });
      replacement.__fakeCatalog = true;
      fleetSocket.dispatchEvent(replacement);
    };
    window.WebSocket = class extends NativeWebSocket {
      constructor(...args) {
        super(...args);
        this.addEventListener("message", event => {
          if (event.__fakeCatalog) return;
          let frame;
          try { frame = JSON.parse(event.data); } catch { return; }
          if (frame.type === "fleet") { fleetSocket = this; fleetFrame = frame; }
          if (frame.type !== "providers") return;
          const codex = frame.providers.find(provider => provider.instanceId === "codex");
          if (!codex) return;
          codex.enabled = true;
          codex.probe = { ...codex.probe, status: "ready", installed: true, models: [{ slug: "fake", name: "Fake", isDefault: true, isCustom: false, capabilities: null }] };
          event.stopImmediatePropagation();
          const replacement = new MessageEvent("message", { data: JSON.stringify(frame) });
          replacement.__fakeCatalog = true;
          this.dispatchEvent(replacement);
        });
      }
    };
  }, config);
  await page.goto("http://127.0.0.1:" + webPort + "/");
  await page.evaluate(async value => {
    const { HostClient } = await import("/src/host/client.ts");
    const { WebSocketTransport } = await import("/src/host/transport.ts");
    const { memoryStorage } = await import("/src/host/outbox.ts");
    window.__df2Client = new HostClient(new WebSocketTransport(value.wsUrl, value.token), { outbox: memoryStorage(), cache: null, demo: null });
  }, config);
  await page.waitForFunction(() => window.__df2Client.getSnapshot().connection === "open", null, { timeout: 8000 }).catch(async error => { console.log("direct connection", await page.evaluate(() => window.__df2Client.getSnapshot().connection)); throw error; });
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await expect(page.locator("[data-new-thread-toolbar]")).not.toContainText("Local");
  const toolbar = page.locator("[data-new-thread-toolbar]");
  async function trayCheck(name) {
    await expect.poll(async () => (await toolbar.locator('[data-slot="composer-context-strip"]').first().boundingBox())?.width ?? 0).toBeGreaterThan(200);
    const layout = await toolbar.evaluate(toolbar => {
      const strip = toolbar.querySelector('[data-slot="composer-context-strip"]');
      const picker = toolbar.querySelector('[aria-label="Run on"]')?.closest('label');
      const visible = node => node && node.getClientRects().length && getComputedStyle(node).visibility === "visible";
      const box = node => { const r = node.getBoundingClientRect(); return { x: r.x, y: r.y, right: r.right, bottom: r.bottom }; };
      if (!visible(strip) || !visible(picker)) throw new Error("missing visible tray or picker");
      const controls = [picker, ...picker.parentElement.querySelectorAll(':scope > span'), ...strip.querySelectorAll('[data-composer-context-control], [aria-label^="Branch:"], label:has([aria-label="Workspace"])')].filter(visible);
      return { strip: box(strip), controls: controls.map(node => ({ name: node.getAttribute('aria-label') || node.textContent.trim(), ...box(node) })) };
    });
    for (const c of layout.controls) assert(c.x >= layout.strip.x - 1 && c.right <= layout.strip.right + 1 && c.y >= layout.strip.y - 1 && c.bottom <= layout.strip.bottom + 1, `${name}: control outside painted tray: ${JSON.stringify(layout)}`);
    for (let i = 0; i < layout.controls.length; i++) for (let j = i + 1; j < layout.controls.length; j++) {
      const a = layout.controls[i], b = layout.controls[j];
      assert(!(a.x < b.right - 1 && a.right > b.x + 1 && a.y < b.bottom - 1 && a.bottom > b.y + 1), `${name}: overlapping controls: ${JSON.stringify(layout)}`);
    }
    await page.screenshot({ path: path.join(evidence, name + ".png") });
    console.log("PASS tray", name, JSON.stringify(layout));
  }
  // Recreate the pre-fix DOM relationship from HEAD^ without altering the checkout.
  await toolbar.evaluate(toolbar => { const strip = toolbar.querySelector('[data-slot="composer-context-strip"]'); const picker = toolbar.querySelector('[aria-label="Run on"]').closest('label').parentElement; toolbar.insertBefore(picker, strip); });
  let beforeFailed = false;
  try { await trayCheck("before-transformed-no-project"); } catch (error) { beforeFailed = true; console.log("EXPECTED RED pre-fix placement:", error.message); await page.screenshot({ path: path.join(evidence, "before-transformed-no-project.png") }); }
  assert(beforeFailed, "pre-fix placement must fail containment");
  await toolbar.evaluate(toolbar => { const picker = toolbar.querySelector('[aria-label="Run on"]').closest('label').parentElement; toolbar.querySelector('[data-slot="composer-context-strip"]').prepend(picker); });
  // Parent decision: retain L1 03fe494ad0 one-machine behavior until a different ruling exists.
  await expect(page.getByLabel("Run on")).toHaveValue("");
  await expect(page.getByLabel("Run on").locator("option")).toHaveCount(1);
  await trayCheck("no-project-1440-closed");
  await page.setViewportSize({ width: 400, height: 1000 });
  await trayCheck("no-project-400-closed");
  await page.setViewportSize({ width: 1440, height: 1000 });
  const palette = page.getByTestId("command-palette");
  // Add a real plain folder through the same host project workflow.
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "Add project" }).click();
  await palette.getByRole("option", { name: /Local folder/ }).click();
  await palette.getByRole("combobox").fill(plainDir);
  await expect(palette.getByText("Loading folders...")).toHaveCount(0, { timeout: 30000 });
  await palette.getByRole("button", { name: /^(Create & )?Add/ }).click();
  await expect(palette).toHaveCount(0, { timeout: 15000 });
  await expect(page.locator("[data-new-thread-hero]")).toContainText("plain-project");
  await expect.poll(() => page.evaluate(async () => { const d = await import("/src/newThreadDraft.ts"); const s = d.readNewThreadDraft(); return s.hostProjects.find(p => p.id === s.projectId)?.workspaceRoot; })).toBe(plainDir);
  await expect(toolbar.locator('[aria-label="Branch: main"]')).toHaveCount(0, { timeout: 15000 });
  await trayCheck("plain-project-1440");
  await page.setViewportSize({ width: 400, height: 1000 });
  await trayCheck("plain-project-400");
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "Add project" }).click();
  await palette.getByRole("option", { name: /Local folder/ }).click();
  await palette.getByRole("combobox").fill(gitDir);
  await expect(palette.getByRole("combobox")).toHaveValue(gitDir);
  await expect(palette.getByText("Loading folders...")).toHaveCount(0, { timeout: 30000 });
  await palette.getByRole("button", { name: /^(Create & )?Add/ }).click();
  await expect(palette).toHaveCount(0, { timeout: 15000 });
  const opened = await page.evaluate(async cwd => new Promise((resolve, reject) => {
    const timer = setTimeout(() => { stop(); reject(new Error("project feed timeout")); }, 10000);
    const stop = window.__df2Client.watchProjects(feed => {
      const project = feed.projects.find(item => item.workspaceRoot === cwd);
      if (!project) return;
      clearTimeout(timer);
      stop();
      resolve(project);
    });
  }), gitDir);
  await expect(page.locator("[data-new-thread-hero]")).toContainText(opened.title);
  await expect(page.locator("[data-new-thread-toolbar]"), "project added after mount must reveal workspace controls").toContainText("Local");
  await expect(page.locator('[data-slot="composer-context-strip"] [aria-label="Run on"]')).toBeVisible();
  const toggle = page.getByRole("button", { name: "Toggle thread details panel" });
  const panel = page.locator('[data-thread-details-panel]');
  const selectors = {
    heading: '[data-new-thread-hero] h1',
    subtitle: '[data-new-thread-hero] p',
    composer: '[data-chat-composer-surface="true"]',
    toolbar: '[data-new-thread-toolbar]',
    runOn: '[aria-label="Run on"]',
  };
  async function bounds() {
    return page.evaluate(selectors => Object.fromEntries(Object.entries(selectors).map(([name, selector]) => {
      const node = document.querySelector(selector);
      if (!node) throw new Error(`missing ${name}: ${selector}`);
      const { x, y, width, height } = node.getBoundingClientRect();
      return [name, { x, y, width, height }];
    })), selectors);
  }
  for (const width of [1440, 700]) {
    await page.setViewportSize({ width, height: 1000 });
    await expect(toggle).toBeVisible();
    if (await panel.isVisible()) await toggle.click();
    await expect(panel).toBeHidden();
    const closed = await bounds();
    const row = await page.locator('[data-new-thread-toolbar]').evaluate(toolbar => {
      const pick = toolbar.querySelector('[aria-label="Run on"]');
      const controls = [...toolbar.querySelectorAll('[data-composer-context-control], [aria-label^="Branch:"]')].filter(node => node.getClientRects().length && getComputedStyle(node).visibility === "visible");
      const box = node => { const { x, y, width, height } = node.getBoundingClientRect(); return { x, y, width, height }; };
      return { picker: box(pick), controls: controls.map(node => ({ text: node.textContent, ...box(node) })) };
    });
    assert(row.controls.length > 0, "workspace and branch controls must be visible");
    assert(row.controls.every(control => control.x >= row.picker.x && Math.abs(control.y - row.picker.y) < 12), "Run on must precede workspace and branch on the same row: " + JSON.stringify(row));
    console.log(`row width ${width}:`, JSON.stringify(row));
    await toggle.click();
    await expect(panel).toBeVisible();
    await expect.poll(async () => await bounds()).toEqual(closed);
    await trayCheck(`git-${width}-open`);
    console.log(`PASS width ${width}:`, JSON.stringify(closed), 'panel', await panel.getAttribute('data-thread-details-panel'));
    await toggle.click();
    await expect(panel).toBeHidden();
    await trayCheck(`git-${width}-closed`);
    await expect.poll(async () => await bounds()).toEqual(closed);
  }
  await page.setViewportSize({ width: 400, height: 1000 });
  await expect(page.locator('[data-slot="composer-context-strip"] [aria-label="Run on"]')).toBeVisible();
  const narrow = await bounds();
  assert(narrow.runOn.x >= narrow.toolbar.x && narrow.runOn.x + narrow.runOn.width <= narrow.toolbar.x + narrow.toolbar.width, "narrow picker must stay within toolbar");
  await trayCheck("git-400-closed");
  await toggle.click();
  await expect(panel).toBeVisible();
  await trayCheck("git-400-open");
  await toggle.click();
  console.log("PASS narrow:", JSON.stringify(narrow));
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.evaluate(() => window.__df1TwoMachines());
  await expect(page.getByLabel("Run on").locator('option')).toHaveCount(2);
  await page.getByLabel("Run on").selectOption("df1-test-remote");
  await expect(page.getByLabel("Run on")).toHaveValue("df1-test-remote");
  await expect(page.locator('[data-new-thread-toolbar] [aria-label^="Branch:"]')).toHaveCount(0);
  await expect(toolbar).not.toContainText("Local");
  await expect(toolbar).toContainText(/Loading machine options|Could not load|not found|unavailable/i, { timeout: 15000 });
  await trayCheck("two-machines-remote-1440");
  await page.setViewportSize({ width: 400, height: 1000 });
  await trayCheck("two-machines-remote-400");
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.getByLabel("Run on").selectOption("");
  await expect(toolbar).toContainText("Local");
  await trayCheck("two-machines-local-1440");
  await page.getByRole("button", { name: "Toggle main sidebar" }).click();
  await expect(page.locator("[data-thread-sidebar-header]")).toBeHidden();
  await expect.poll(async () => (await bounds()).composer.x).toBeGreaterThan(0);
  const collapsed = await bounds();
  await toggle.click();
  await expect(panel).toBeVisible();
  await expect.poll(async () => await bounds()).toEqual(collapsed);
  console.log("PASS collapsed sidebar:", JSON.stringify(collapsed));
  await toggle.click();
  await expect(panel).toBeHidden();
  const beforeRightPanel = await bounds();
  await page.getByRole("button", { name: "Toggle right panel", exact: true }).click();
  console.log("right panel toggle bounds:", JSON.stringify({ before: beforeRightPanel, after: await bounds() }));
  const withRightPanel = await bounds();
  await toggle.click();
  await expect(panel).toBeVisible();
  await expect.poll(async () => await bounds()).toEqual(withRightPanel);
  console.log("PASS details with right panel open:", JSON.stringify(withRightPanel));
  for (const name of ["Toggle terminal drawer", "Toggle right panel", "New side chat"]) {
    const control = page.getByRole("button", { name, exact: true });
    console.log(`${name}:`, await control.count() ? (await control.first().isEnabled() ? "enabled" : "disabled") : "absent");
  }
} catch (error) {
  if (page) await page.screenshot({ path: path.join(evidence, "failure.png") }).catch(() => {});
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 1;
} finally {
  if (page) await page.evaluate(() => window.__df2Client?.close()).catch(() => {});
  if (browser) await browser.close().catch(() => {});
  for (const child of children.reverse()) await stopChild(child).catch(() => {});
  await fs.rm(root, { recursive: true, force: true });
}
