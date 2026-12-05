import { expect, test, type Page } from "@playwright/test";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";

const root = path.resolve(import.meta.dirname, "../../..");
const hostBin = process.env.GOAT2_HOST_BIN ?? path.join(root, "target/debug/goat2-host");
const recording = path.join(root, "crates/goat2-engine-codex/tests/fixtures/codex-0.167.0/basic.json");
const scratch = path.join(homedir(), ".cache/goat2/scratch/pc-provider-e2e");
const token = "pc-provider-e2e-fixture-token";

function alive(pid: number): boolean {
  try { process.kill(pid, 0); return true; } catch (e) { if ((e as NodeJS.ErrnoException).code === "ESRCH") return false; throw e; }
}
async function stopHost(host: ChildProcess, pidFile: string) {
  if (host.pid && host.exitCode === null && host.signalCode === null) {
    await new Promise<void>((resolve) => {
      const timer = setTimeout(() => host.kill("SIGKILL"), 5000);
      host.once("exit", () => { clearTimeout(timer); resolve(); });
      host.kill("SIGTERM");
    });
  }
  const pids = existsSync(pidFile) ? readFileSync(pidFile, "utf8").split("\n").map(Number).filter((n) => n > 1) : [];
  for (const pid of pids) if (alive(pid)) process.kill(pid, "SIGKILL");
  await expect.poll(() => pids.filter(alive), { timeout: 10_000, message: "fixture provider processes must exit" }).toEqual([]);
}
async function pickSkills(page: Page) {
  const editor = page.getByTestId("composer-editor").filter({ visible: true });
  await expect(editor).toHaveCount(1);
  const provider = page.locator('[data-composer-item-id="skill:catalog:workspace:review"]');
  const global = page.locator('[data-composer-item-id="skill:catalog:codex:review"]');
  for (const trigger of ["$review", "/skill:review"]) {
    for (const origin of ["provider", "global"] as const) {
      await editor.click();
      await page.keyboard.press("ControlOrMeta+A"); await page.keyboard.press("Backspace");
      await page.keyboard.type(trigger);
      await expect(provider).toBeVisible();
      await expect(global).toBeVisible();
      await (origin === "provider" ? provider : global).click();
      if (origin === "provider") {
        await expect(editor).toHaveText("$review ");
        await expect(editor.locator('[data-composer-skill-chip="true"]')).toHaveCount(0);
      } else {
        await expect(editor.locator('[data-composer-skill-chip="true"]')).toHaveCount(1);
      }
    }
  }
}

test("real host scopes provider skill menus to thread and bot worktrees", async ({ page }) => {
  if (!existsSync(hostBin)) throw new Error("Build target/debug/goat2-host before this real-host proof");
  try { execFileSync("pgrep", ["-x", "goat2-host"], { stdio: "ignore" }); throw new Error("Another goat2-host is running; refusing a second host"); }
  catch (error) { if ((error as { status?: number }).status !== 1) throw error; }
  rmSync(scratch, { recursive: true, force: true });
  const repo = path.join(scratch, "repo");
  const botCwd = path.join(scratch, "bot-worktree");
  const data = path.join(scratch, "data");
  const pidFile = path.join(scratch, "provider-pids");
  const cwdFile = path.join(scratch, "provider-cwds");
  mkdirSync(repo, { recursive: true });
  const git = (...args: string[]) => execFileSync("git", ["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", ...args], { cwd: repo, stdio: "ignore" });
  git("init", "-q", "-b", "main");
  writeFileSync(path.join(repo, "base.txt"), "base\n");
  git("add", "base.txt"); git("commit", "-qm", "base");
  git("worktree", "add", "-qb", "bot-fixture", botCwd);
  mkdirSync(path.join(botCwd, ".codex/skills/review"), { recursive: true });
  writeFileSync(path.join(botCwd, ".codex/skills/review/SKILL.md"), "---\nname: review\ndescription: global review\n---\nGlobal fixture.\n");
  const fake = path.join(scratch, "fake-codex.cjs");
  writeFileSync(fake, `#!${process.execPath}
const fs = require('node:fs'); const readline = require('node:readline'); const path = require('node:path');
if (process.argv.includes('--version')) { process.stdout.write('codex-cli 0.167.0\\n'); process.exit(0); }
fs.appendFileSync(${JSON.stringify(pidFile)}, process.pid + '\\n');
const entries = JSON.parse(fs.readFileSync(${JSON.stringify(recording)}, 'utf8')).entries;
const response = id => structuredClone(entries.find(e => e.type === 'emit_inbound' && e.frame.id === id).frame.result);
const notice = method => structuredClone(entries.find(e => e.type === 'emit_inbound' && e.frame.method === method).frame.params);
const send = x => process.stdout.write(JSON.stringify(x) + '\\n');
readline.createInterface({ input: process.stdin }).on('line', line => {
  const r = JSON.parse(line); if (r.id == null) return; let result;
  switch (r.method) {
    case 'initialize': result = response(1); break;
    case 'account/read': result = { account: null, requiresOpenaiAuth: false }; break;
    case 'config/read': result = { config: {}, origins: {} }; break;
    case 'model/list': result = { data: [{id:'gpt-6-luna',model:'gpt-6-luna',displayName:'Fixture',hidden:false,isDefault:true,supportedReasoningEfforts:[],defaultReasoningEffort:'medium'}], nextCursor:null }; break;
    case 'account/rateLimits/read': result = { rateLimits: { limitId:null, limitName:null, primary:null, secondary:null } }; break;
    case 'skills/list': { const cwd = r.params.cwds[0]; fs.appendFileSync(${JSON.stringify(cwdFile)}, JSON.stringify(cwd) + '\\n'); result = {data:[{cwd,skills:[{name:'review',path:path.join(cwd,'provider-skills/review/SKILL.md'),scope:'project',enabled:true}]}]}; break; }
    case 'thread/start': result = response(2); result.thread.id = 'fixture-' + process.pid; result.thread.cwd = r.params.cwd; result.cwd = r.params.cwd; break;
    case 'turn/start': { result = response(4); send({id:r.id,result}); send({method:'turn/started',params:notice('turn/started')}); send({method:'item/completed',params:entries.filter(e=>e.type==='emit_inbound'&&e.frame.method==='item/completed').at(-1).frame.params}); send({method:'turn/completed',params:notice('turn/completed')}); return; }
    default: send({id:r.id,error:{code:-32601,message:'unsupported'}}); return;
  } send({id:r.id,result});
});
`, { mode: 0o755 });
  const forge = path.join(scratch, "forge.cjs");
  writeFileSync(forge, `require('node:fs').appendFileSync(${JSON.stringify(pidFile)}, process.pid + '\\n'); process.stdin.resume();\n`);
  const host = spawn(hostBin, ["serve", "--data-dir", data, "--port", "0"], {
    cwd: botCwd,
    env: { PATH: process.env.PATH, HOME: botCwd, GOAT2_ENGINE: "codex", GOAT2_CODEX_BIN: fake, GOAT2_HOST_TOKEN: token, GOAT2_SHELL_PROBE: "0", GOAT2_FORGE_HELPER_NODE: process.execPath, GOAT2_FORGE_HELPER_ENTRY: forge, GOAT2_DEV_ALLOWED_ORIGINS: `http://localhost:${process.env.GOAT2_WEB_PORT ?? "5786"}` },
    stdio: ["ignore", "pipe", "ignore"],
  });
  try {
    const ready = await new Promise<{ wsUrl: string }>((resolve, reject) => {
      const lines = createInterface({ input: host.stdout! });
      const timer = setTimeout(() => finish(new Error("host readiness timed out")), 20_000);
      const finish = (error?: Error, value?: {wsUrl: string}) => { clearTimeout(timer); lines.close(); host.removeListener("exit", exited); host.removeListener("error", failed); if (error) reject(error); else resolve(value!); };
      const exited = () => finish(new Error("host exited before readiness"));
      const failed = () => finish(new Error("host failed to start"));
      host.once("exit", exited); host.once("error", failed);
      lines.once("line", line => { try { finish(undefined, JSON.parse(line)); } catch { finish(new Error("invalid readiness")); } });
    });
    await page.goto(`/?host=${encodeURIComponent(ready.wsUrl)}&token=${encodeURIComponent(token)}`);
    const thread = await page.evaluate(({ url, token, repo }) => new Promise<string>((resolve, reject) => {
      const ws = new WebSocket(`${url}?token=${encodeURIComponent(token)}`);
      const timer = setTimeout(() => { ws.close(); reject(new Error("fixture thread timed out")); }, 30_000);
      const fail = () => { clearTimeout(timer); ws.close(); reject(new Error("fixture thread creation failed")); };
      ws.onerror = fail;
      ws.onopen = () => ws.send(JSON.stringify({ type:"open_project_folder",reqId:"project",clientRequestId:"pc-project",workspaceRoot:repo }));
      ws.onmessage = event => { const f = JSON.parse(event.data); if (f.reqId === "project") { if (!f.ok || !f.value?.projectOpened?.project?.id) return fail(); ws.send(JSON.stringify({type:"start_thread",reqId:"thread",clientRequestId:"pc-thread",kind:"user",title:"Provider skills worktree",projectId:f.value.projectOpened.project.id,modelSelection:{instanceId:"codex",model:"gpt-6-luna"},runtimeMode:"full-access",cwd:repo,workspaceStrategy:{type:"worktree",branch:"pc-fixture",baseRef:"HEAD",startFromOrigin:false},text:"Fixture"})); } else if (f.reqId === "thread") { clearTimeout(timer); ws.close(); if (!f.ok || !f.value?.threadId) reject(new Error("start thread refused")); else resolve(f.value.threadId); } };
    }), { url: ready.wsUrl, token, repo });
    await page.setViewportSize({ width:1440, height:900 });
    await page.getByRole("button", { name:"Threads", exact:true }).click();
    const shelf = page.getByTestId("sidebar-settled-shelf-toggle"); if (await shelf.isVisible()) await shelf.click();
    await page.locator(`[data-sidebar-row="goat2-local:${thread}"][data-testid="sidebar-row-card"]`).click();
    await pickSkills(page);
    await page.getByRole("button", { name:"GOAT", exact:true }).first().click();
    await expect(page.getByLabel("Message GOAT")).toBeVisible();
    await expect.poll(() => page.evaluate(async () => {
      const modulePath = "/src/host/HostProvider.tsx";
      const { getActiveHostClient } = await import(/* @vite-ignore */ modulePath);
      const state = getActiveHostClient()?.getSnapshot().state;
      const bot = state && Object.values(state.bots).find((entry) => entry.role === "main");
      return Boolean(bot && state.cards[bot.sessionThreadId]);
    }), { timeout: 20_000, message: "main bot card must be loaded" }).toBe(true);
    await page.evaluate(async () => {
      const modulePath = "/src/host/HostProvider.tsx";
      const { getActiveHostClient } = await import(/* @vite-ignore */ modulePath);
      const client = getActiveHostClient();
      const state = client.getSnapshot().state;
      const bot = Object.values(state.bots).find((entry) => entry.role === "main");
      if (!bot) throw new Error("main bot is unavailable");
      const result = await client.command({ type: "change_thread", threadId: bot.sessionThreadId, modelSelection: { instanceId: "codex", model: "gpt-6-luna" } });
      if (!result.ok) throw new Error("could not select fixture provider for bot");
    });
    await expect.poll(() => page.evaluate(async () => {
      const modulePath = "/src/host/HostProvider.tsx";
      const { getActiveHostClient } = await import(/* @vite-ignore */ modulePath);
      const state = getActiveHostClient()?.getSnapshot().state;
      const bot = state && Object.values(state.bots).find((entry) => entry.role === "main");
      return bot && state.cards[bot.sessionThreadId]?.engine.modelSelection.instanceId;
    }), { timeout: 20_000, message: "main bot must use the fake Codex provider" }).toBe("codex");
    await expect.poll(() => existsSync(cwdFile) && readFileSync(cwdFile, "utf8").split("\n").filter(Boolean).some(line => JSON.parse(line) === botCwd), { timeout: 20_000, message: "bot composer must refresh its own cwd" }).toBe(true);
    await expect.poll(() => page.evaluate(async cwd => {
      const modulePath = "/src/host/HostProvider.tsx";
      const { getActiveHostClient } = await import(/* @vite-ignore */ modulePath);
      const client = getActiveHostClient();
      return new Promise<boolean>(resolve => {
        const stop = client.watchProviders(entries => {
          resolve(Boolean(entries.find(entry => entry.instanceId === "codex")?.workspaceSnapshots?.find(snapshot => snapshot.cwd === cwd)?.skills.some(skill => skill.name === "review")));
        });
        stop();
      });
    }, botCwd), { timeout: 20_000, message: "bot workspace inventory must reach the client" }).toBe(true);
    await pickSkills(page);
    const cwds = readFileSync(cwdFile, "utf8").trim().split("\n").map(line => JSON.parse(line) as string);
    expect(cwds).toContain(botCwd);
    expect(cwds).not.toContain(repo);
    expect(cwds.some(cwd => cwd !== repo && cwd !== botCwd && cwd.includes("worktrees"))).toBe(true);
  } finally {
    await stopHost(host, pidFile);
    rmSync(scratch, { recursive:true, force:true });
  }
});
