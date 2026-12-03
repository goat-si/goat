import { expect, test } from "@playwright/test";
import { spawn, execFileSync } from "node:child_process";
import { once } from "node:events";
import { mkdir, rm, writeFile, readFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { randomUUID } from "node:crypto";
import { createInterface } from "node:readline";

test("real host resolves origin and inserts a repository PR mention", async ({ page }) => {
  const root = resolve(import.meta.dirname, "../../..");
  const scratch = join(homedir(), ".cache/goat2/scratch/pr-panel/wp1-browser");
  await mkdir(join(homedir(), ".cache/goat2/scratch/pr-panel"), { recursive: true });
  await rm(scratch, { recursive: true, force: true });
  await mkdir(scratch, { recursive: false });
  const repo = join(scratch, "repo");
  const duplicate = join(scratch, "duplicate");
  const data = join(scratch, "host");
  let child: ReturnType<typeof spawn> | undefined;
  try {
    await mkdir(repo); await mkdir(duplicate); await mkdir(data); await mkdir(join(data, "forge-credentials"));
    execFileSync("git", ["init", "-q", repo]);
    execFileSync("git", ["-C", repo, "remote", "add", "origin", "git@github.com:fixture/repo.git"]);
    execFileSync("git", ["init", "-q", duplicate]);
    execFileSync("git", ["-C", duplicate, "remote", "add", "origin", "https://github.com/fixture/repo.git"]);
    const id = randomUUID();
    await writeFile(join(data, "forge-credentials", `credential-${id}.bin`), JSON.stringify({ version: 1, id, generation: 1, provider: "github", origin: "https://github.com", account: "fixture", material: { kind: "value", value: "synthetic-wp1-only" } }), { mode: 0o600 });
    child = spawn(join(root, "target/debug/goat2-host"), ["--data-dir", data, "--port", "0"], { env: { ...process.env, GOAT2_ENGINE: "fake", GOAT2_HOST_TOKEN: "synthetic-wp1-ui", GOAT2_SHELL_PROBE: "0", GOAT2_FORGE_HELPER_NODE: process.execPath, GOAT2_FORGE_HELPER_ENTRY: join(import.meta.dirname, "pr-wp1-helper.cjs") }, stdio: ["pipe", "pipe", "ignore"] });
    const hostStdout = child.stdout;
    if (!hostStdout) throw new Error("host stdout is not piped");
    const lines = createInterface({ input: hostStdout });
    const ready = await Promise.race([once(lines, "line").then(([line]) => JSON.parse(String(line)) as { wsUrl: string }), once(child, "exit").then(() => { throw new Error("host exited before ready"); }), new Promise<never>((_, reject) => setTimeout(() => reject(new Error("host did not become ready")), 30_000))]);
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(`/?host=${encodeURIComponent(ready.wsUrl)}&token=synthetic-wp1-ui`);
    const auth = await page.evaluate(async (wsUrl) => {
      const url = new URL(wsUrl); url.protocol = "http:"; url.pathname = "/auth/ws-ticket";
      try { return (await fetch(url, { method: "POST", headers: { Authorization: "Bearer synthetic-wp1-ui" } })).status; }
      catch { return 0; }
    }, ready.wsUrl);
    expect(auth, "host ticket endpoint reachable from web app").toBe(200);
    await expect.poll(() => page.evaluate(async () => {
      const module = await import("/src/host/HostProvider.tsx");
      return module.getActiveHostClient()?.getSnapshot().connection;
    }), { message: "web app connects to the real host" }).toBe("open");
    await page.evaluate(async () => {
      const module = await import("/src/host/HostProvider.tsx");
      module.getActiveHostClient()!.commandTimeoutMs = 120_000;
    });
    const project = await page.evaluate(async (workspaceRoot) => {
      const module = await import("/src/host/HostProvider.tsx");
      const result = await module.getActiveHostClient()!.command({ type: "open_project_folder", workspaceRoot });
      return result.ok;
    }, repo);
    expect(project).toBe(true);
    await page.getByRole("button", { name: "Threads", exact: true }).click();
    await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
    await page.locator("[data-draft-project-trigger]").click();
    await page.getByRole("option", { name: /repo/ }).click();
    await expect(page.locator("[data-new-thread-hero]").getByRole("heading")).toContainText("repo");
    await expect.poll(() => page.evaluate(async () => (await import("/src/host/HostProvider.tsx")).getActiveHostClient()?.getSnapshot().connection), { message: "host connection is open before the list request" }).toBe("open");
    await page.evaluate(async (cwd) => {
      const module = await import("/src/host/HostProvider.tsx");
      const pending = module.getActiveHostClient()!.pullRequestList({ cwd, state: "all", involvement: "all", limit: 20 }).then((result) => result.ok ? { ok: true, count: result.value?.pullRequestList?.items.length, scopeId: result.value?.pullRequestList?.scopeId } : { ok: false, reason: result.error?.reason });
      (window as unknown as { __wp1Probe: typeof pending }).__wp1Probe = pending;
    }, repo);
    try {
      await expect.poll(() => readFile(join(scratch, "helper-events"), "utf8").catch(() => ""), { timeout: 20_000, message: "fixture helper starts and receives the list request" }).toContain("pr.list");
    } catch (error) {
      const connection = await page.evaluate(async () => (await import("/src/host/HostProvider.tsx")).getActiveHostClient()?.getSnapshot().connection);
      throw new Error(`fixture helper did not receive the request; connection=${connection}, host exit=${child.exitCode}, signal=${child.signalCode}`, { cause: error });
    }
    const probe = await page.evaluate(async () => {
      const pending = (window as unknown as { __wp1Probe: Promise<{ ok: boolean; count?: number; scopeId?: string; reason?: string }> }).__wp1Probe;
      return Promise.race([pending, new Promise<{ ok: false; reason: string }>((resolve) => setTimeout(() => resolve({ ok: false, reason: "timeout" }), 30_000))]);
    });
    const helperEvents = await readFile(join(scratch, "helper-events"), "utf8").catch(() => "helper not started");
    expect(probe, `helper events: ${helperEvents}`).toEqual({ ok: true, count: 1, scopeId: expect.any(String) });
    const secondScope = await page.evaluate(async (cwd) => {
      const module = await import("/src/host/HostProvider.tsx");
      const client = module.getActiveHostClient()!;
      const project = await client.command({ type: "open_project_folder", workspaceRoot: cwd });
      if (!project.ok) return null;
      const page = await client.pullRequestList({ cwd, state: "all", involvement: "all", limit: 20 });
      return page.ok ? page.value?.pullRequestList?.scopeId : null;
    }, duplicate);
    expect(secondScope).toEqual("scopeId" in probe ? probe.scopeId : undefined);
    const empty = await page.evaluate(async (cwd) => {
      const module = await import("/src/host/HostProvider.tsx");
      const result = await module.getActiveHostClient()!.pullRequestList({ cwd, query: "empty", state: "all", involvement: "all", limit: 20 });
      return result.ok ? result.value?.pullRequestList : null;
    }, duplicate);
    expect(empty).toMatchObject({ scopeId: secondScope, items: [] });
    const mismatch = await page.evaluate(async (cwd) => {
      const module = await import("/src/host/HostProvider.tsx");
      const result = await module.getActiveHostClient()!.pullRequestList({ cwd, state: "all", involvement: "all", limit: 20, cursor: { updatedBefore: "2026-12-01T00:00:00Z", delivered: 1, scopeHash: "0".repeat(64) } });
      return result.ok ? "success" : result.error?.reason;
    }, repo);
    expect(mismatch).toBe("bad_request");
    const failures = await page.evaluate(async (cwd) => {
      const module = await import("/src/host/HostProvider.tsx");
      const client = module.getActiveHostClient()!;
      const base = { cwd, state: "all" as const, involvement: "all" as const, limit: 20 };
      const inputs = [{ ...base, host: "git.example", repository: "fixture/repo" }, ...["unauthorized", "forbidden", "unavailable", "limited"].map((query) => ({ ...base, query }))];
      return Promise.all(inputs.map(async (input) => {
        const reply = await client.pullRequestList(input);
        return reply.ok ? { reason: "success" } : { reason: reply.error?.reason, details: reply.error?.details };
      }));
    }, repo);
    expect(failures.map((failure) => failure.reason)).toEqual(["authentication_required", "authentication_required", "forbidden", "not_available", "rate_limited"]);
    expect(failures[4]?.details).toEqual({ retryAt: 1900000000000 });
    const oversized = await page.evaluate(async (cwd) => {
      const module = await import("/src/host/HostProvider.tsx");
      const result = await module.getActiveHostClient()!.pullRequestList({ cwd, query: "oversize", state: "all", involvement: "all", limit: 20 });
      return result.ok ? "success" : result.error?.message;
    }, repo);
    expect(oversized).toBe("Pull request list is too large; narrow it with filters.");
    const malformed = await page.evaluate(async (cwd) => {
      const module = await import("/src/host/HostProvider.tsx");
      const result = await module.getActiveHostClient()!.pullRequestList({ cwd, query: "malformed", state: "all", involvement: "all", limit: 20 });
      return result.ok ? "success" : result.error?.reason;
    }, repo);
    expect(malformed).toBe("internal");
    await page.evaluate(async (cwd) => {
      const module = await import("/src/host/HostProvider.tsx");
      const pending = module.getActiveHostClient()!.pullRequestList({ cwd, query: "canary", state: "all", involvement: "all", limit: 20 }).then((result) => ({ reason: result.ok ? "success" : result.error?.reason, leaked: JSON.stringify(result).includes("synthetic-wp1-only") }));
      (window as unknown as { __wp1Canary: typeof pending }).__wp1Canary = pending;
    }, repo);
    await expect.poll(async () => (await readFile(join(scratch, "helper-events"), "utf8")).split("\n").filter((line) => line === "started").length, { timeout: 10_000, message: "replacement helper starts" }).toBeGreaterThanOrEqual(2);
    const canary = await page.evaluate(() => (window as unknown as { __wp1Canary: Promise<{ reason?: string; leaked: boolean }> }).__wp1Canary);
    expect(canary).toEqual({ reason: "internal", leaked: false });
    const input = page.getByLabel("Message", { exact: true });
    await input.fill("#77");
    const row = page.locator('[data-composer-item-id="pr:77"]');
    await expect(row).toContainText("Browser fixture pull request");
    await row.click();
    await expect(input).toContainText("#77 Browser fixture pull request");
    await input.fill("#88");
    const exact = page.locator('[data-composer-item-id="pr:88"]');
    await expect(exact).toContainText("Exact lookup fixture");
    await exact.click();
    await expect(input).toContainText("#88 Exact lookup fixture");
  } finally {
    if (child && child.exitCode === null && child.signalCode === null) {
      const exited = once(child, "exit");
      child.stdin?.end();
      await Promise.race([exited, new Promise((resolve) => setTimeout(resolve, 5000))]);
      if (child.exitCode === null && child.signalCode === null) { child.kill("SIGKILL"); await exited; }
    }
    await rm(scratch, { recursive: true, force: true });
  }
});
