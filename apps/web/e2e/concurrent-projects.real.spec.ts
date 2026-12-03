import { expect, test, type Page } from "@playwright/test";
import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";
import { createInterface } from "node:readline";

const repo = resolve(process.cwd(), "../..");
const root = resolve(homedir(), ".cache/goat2/scratch/df2/concurrent-projects-e2e");
const origin = `http://127.0.0.1:${Number(process.env.GOAT2_WEB_PORT ?? 5746)}`;
const token = "df2-concurrent-projects-test";

async function startHost(data: string) {
  const host = spawn(resolve(repo, "target/debug/goat2-host"), [], {
    cwd: repo, stdio: ["pipe", "pipe", "pipe"],
    env: { ...process.env, GOAT2_DATA_DIR: data, GOAT2_HOST_PORT: "0", GOAT2_HOST_TOKEN: token, GOAT2_DEV_ALLOWED_ORIGINS: origin },
  });
  host.stderr.resume();
  const lines = createInterface({ input: host.stdout });
  let timer: ReturnType<typeof setTimeout> | undefined;
  const abort = new AbortController();
  try {
    const [line] = await Promise.race([
      once(lines, "line", { signal: abort.signal }) as Promise<[string]>,
      once(host, "exit", { signal: abort.signal }).then(() => { throw new Error("Host exited before readiness"); }),
      new Promise<never>((_, reject) => { timer = setTimeout(() => reject(new Error("Host readiness timed out")), 20_000); }),
    ]);
    const wsUrl = (JSON.parse(line) as { wsUrl?: string }).wsUrl;
    if (!wsUrl) throw new Error("Host readiness omitted wsUrl");
    return { host, wsUrl };
  } catch (error) {
    await stopHost(host);
    throw error;
  } finally { clearTimeout(timer); abort.abort(); lines.close(); host.stdout.resume(); }
}
async function stopHost(host: ChildProcessWithoutNullStreams) {
  if (host.exitCode !== null || host.signalCode !== null || host.pid === undefined) return;
  const exited = once(host, "exit").then(() => {});
  let timer: ReturnType<typeof setTimeout> | undefined;
  host.stdin.end();
  const stopped = await Promise.race([exited.then(() => true), new Promise<false>((done) => { timer = setTimeout(() => done(false), 5000); })]);
  clearTimeout(timer);
  if (!stopped) {
    host.kill("SIGKILL"); await exited;
  }
}
async function addProject(page: Page, folder: string) {
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "Add project" }).click();
  const palette = page.getByTestId("command-palette");
  await palette.getByRole("option", { name: /Local folder/ }).click();
  await palette.getByRole("combobox").fill(folder);
  await palette.getByRole("button", { name: /^(Create & )?Add/ }).click();
}
async function checkProjects(page: Page) {
  await page.getByLabel("Filter threads by project", { exact: true }).click();
  await expect(page.getByRole("option", { name: "project-alpha", exact: true })).toBeVisible();
  await expect(page.getByRole("option", { name: "project-beta", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await page.locator("[data-draft-project-trigger]").click();
  await expect(page.getByRole("option", { name: "project-alpha", exact: true })).toBeVisible();
  await expect(page.getByRole("option", { name: "project-beta", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
}

test("concurrent browser contexts retain both projects across reload and host restart", async ({ browser }) => {
  mkdirSync(root, { recursive: true });
  const run = resolve(root, `run-${process.pid}`);
  mkdirSync(run);
  const alpha = resolve(run, "project-alpha"), beta = resolve(run, "project-beta");
  mkdirSync(alpha); mkdirSync(beta);
  let host: ChildProcessWithoutNullStreams | undefined;
  const contexts = await Promise.all([browser.newContext(), browser.newContext()]);
  try {
    const first = await startHost(resolve(run, "data")); host = first.host;
    const pages = await Promise.all(contexts.map((context) => context.newPage()));
    const open = (wsUrl: string) => Promise.all(pages.map((page) => page.goto(`${origin}/?host=${encodeURIComponent(wsUrl)}&token=${encodeURIComponent(token)}`)));
    for (const page of pages) page.on("pageerror", (error) => console.error("Browser error:", error.message));
    await open(first.wsUrl);
    await Promise.all(pages.map((page) => page.getByRole("button", { name: "Threads", exact: true }).click()));
    await Promise.all(pages.map((page) => page.locator("[data-thread-sidebar-header]").waitFor()));
    await Promise.all([addProject(pages[0], alpha), addProject(pages[1], beta)]);
    await Promise.all(pages.map(checkProjects));
    await Promise.all(pages.map((page) => page.reload()));
    await Promise.all(pages.map(checkProjects));
    await stopHost(host); host = undefined;
    const second = await startHost(resolve(run, "data")); host = second.host;
    await open(second.wsUrl);
    await Promise.all(pages.map(checkProjects));
  } finally {
    await Promise.all(contexts.map((context) => context.close()));
    if (host) await stopHost(host);
    rmSync(run, { recursive: true, force: true });
  }
});
