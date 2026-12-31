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
const root = path.join(process.env.HOME, ".cache/goat2/scratch/df2/f3", `real-host-${process.pid}`);
await fs.mkdir(root, { recursive: false });
const dataDir = path.join(root, "data");
const gitDir = path.join(root, "git-project");
const evidence = path.join(root, "evidence");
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
  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1440, height: 1000 } });
  page = await context.newPage();
  page.on("pageerror", error => console.log("pageerror", error.message));
  page.on("console", message => { if (message.type() === "error" || message.type() === "warning") console.log("browser", message.type(), message.text().slice(0, 500)); });
  await page.addInitScript(value => {
    window.goat2Host = value;
    // FakeEngine's probe is unsupported, so provide its catalog to the UI; all project,
    // thread, workspace and card traffic still goes to the real host.
    const NativeWebSocket = window.WebSocket;
    window.WebSocket = class extends NativeWebSocket {
      constructor(...args) {
        super(...args);
        this.addEventListener("message", event => {
          if (event.__fakeCatalog) return;
          let frame;
          try { frame = JSON.parse(event.data); } catch { return; }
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
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "Add project" }).click();
  const palette = page.getByTestId("command-palette");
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
  await page.evaluate(async projectId => {
    const answer = await window.__df2Client.command({ type: "update_project", projectId, scripts: [{ id: "setup", name: "Setup", command: "pwd", icon: "terminal", runOnWorktreeCreate: false }] });
    if (!answer.ok) throw new Error("update_project with a forward-compatible script icon failed");
  }, opened.id);
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await expect(page.locator("[data-thread-sidebar-header]")).toBeVisible();
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await expect(page.locator("[data-new-thread-hero]")).toContainText(opened.title);
  await expect(page.locator("[data-new-thread-toolbar]"), "real-host NewThreadToolbar must show workspace controls").toContainText("Local", { timeout: 5000 });
  await expect(page.locator("[data-thread-details-panel]"), "real-host details must show Version Control").toContainText("Version Control", { timeout: 5000 });
  const toolbar = page.locator("[data-new-thread-toolbar]");
  await toolbar.locator("[data-composer-context-control]").filter({ hasText: "Local" }).first().click();
  await page.getByRole("menuitemradio", { name: "New worktree" }).click();
  await expect(toolbar).toContainText("New worktree");
  await page.getByLabel("Message", { exact: true }).fill("Finding 3 worktree proof");
  await page.getByLabel("Message", { exact: true }).press("Enter");
  await expect.poll(() => page.evaluate(root => Object.values(window.__df2Client.getSnapshot().state.cards).find(card => card.workspace?.root === root)?.workspace ?? null, gitDir), { timeout: 30000 }).toMatchObject({ mode: "worktree", managed: true, branch: expect.any(String) });
  console.log("PASS real host: Local, Version Control, managed worktree and branch");
} catch (error) {
  if (page) console.log("cards and alerts", await page.evaluate(() => ({ cards: Object.values(window.__df2Client?.getSnapshot().state.cards ?? {}).map(card => ({ title: card.title, workspace: card.workspace })), alerts: [...document.querySelectorAll('[role="alert"]')].map(node => node.textContent) })).catch(() => null));
  if (page) await page.screenshot({ path: path.join(evidence, "failure.png") }).catch(() => {});
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 1;
} finally {
  if (page) await page.evaluate(() => window.__df2Client?.close()).catch(() => {});
  if (browser) await browser.close().catch(() => {});
  for (const child of children.reverse()) await stopChild(child).catch(() => {});
  await fs.rm(root, { recursive: true, force: true });
}

