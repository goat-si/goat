import { expect, test, chromium, type Page } from "@playwright/test";
import { spawn, execFileSync, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";

const hostBin = process.env.GOAT2_HOST_BIN ?? path.resolve(import.meta.dirname, "../../../target/debug/goat2-host");
const scratch = path.join(os.homedir(), ".cache/goat2/scratch/cl/e2e-real-host");
const chrome = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH ?? (!existsSync(chromium.executablePath()) && existsSync("/usr/local/bin/google-chrome") ? "/usr/local/bin/google-chrome" : undefined);
if (chrome) test.use({ launchOptions: { executablePath: chrome } });
test.describe.configure({ mode: "serial" });
test.skip(!existsSync(hostBin) && process.env.GOAT2_REAL_HOST_E2E !== "1", "build goat2-host for real-host clone tests");

const hosts: ChildProcess[] = [];
test.beforeAll(() => {
  if (!existsSync(hostBin)) throw new Error(`Real-host E2E requested but binary is missing: ${hostBin}`);
  rmSync(scratch, { recursive: true, force: true });
  mkdirSync(scratch, { recursive: true });
});
test.afterAll(async () => {
  for (const host of hosts) {
    if (host.pid && host.exitCode === null && host.signalCode === null) {
      const exited = new Promise<void>((resolve) => host.once("exit", () => resolve()));
      try { process.kill(-host.pid, "SIGTERM"); } catch { /* process already exited */ }
      const timer = setTimeout(() => { if (host.pid) { try { process.kill(-host.pid, "SIGKILL"); } catch { /* already exited */ } } }, 5000);
      await exited;
      clearTimeout(timer);
    }
  }
  rmSync(scratch, { recursive: true, force: true });
});

async function startHost(data: string, extraPath?: string) {
  const host = spawn(hostBin, ["serve", "--data-dir", data, "--port", "0"], {
    detached: true,
    env: { ...process.env, PATH: extraPath ? `${extraPath}:${process.env.PATH ?? ""}` : process.env.PATH, GOAT2_ENGINE: "fake", GOAT2_SHELL_PROBE: "0", GOAT2_DEV_ALLOWED_ORIGINS: `http://localhost:${process.env.GOAT2_WEB_PORT ?? "5733"}` },
    stdio: "ignore",
  });
  hosts.push(host);
  const record = path.join(data, "host.json");
  await expect.poll(() => existsSync(record), { timeout: 20_000 }).toBe(true);
  const { port, token } = JSON.parse(readFileSync(record, "utf8")) as { port: number; token: string };
  return { wsUrl: `ws://127.0.0.1:${port}/ws`, token };
}
async function connect(page: Page, host: { wsUrl: string; token: string }) {
  await page.goto(`/?host=${encodeURIComponent(host.wsUrl)}&token=${encodeURIComponent(host.token)}`);
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await page.waitForSelector("[data-thread-sidebar-header]");
}
async function openClone(page: Page, url: string, destination: string) {
  await page.locator("[data-thread-sidebar-header]").getByRole("button", { name: "New thread" }).click();
  await page.locator("[data-draft-project-trigger]").click();
  await page.getByRole("option", { name: "Add project" }).click();
  const palette = page.getByTestId("command-palette");
  await palette.getByRole("option", { name: /Git URL/ }).click();
  const input = palette.getByRole("combobox");
  await input.fill(url);
  await input.press("Enter");
  await input.fill(destination);
  await palette.getByRole("button", { name: /^(Create & )?Clone/ }).click();
  return palette;
}
function createBareRepo() {
  const bare = path.join(scratch, "bare.git");
  const work = path.join(scratch, "work");
  mkdirSync(work, { recursive: true });
  execFileSync("git", ["init", "--bare", "-q", bare]);
  const git = (...args: string[]) => execFileSync("git", ["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", ...args], { cwd: work });
  git("init", "-q");
  writeFileSync(path.join(work, "README.md"), "hello from bare repo\n");
  git("add", "README.md");
  git("commit", "-qm", "initial");
  git("push", "-q", bare, "HEAD");
  return bare;
}

test("clones and registers a real bare repository", async ({ page }) => {
  const bare = createBareRepo();
  const data = path.join(scratch, "data-success");
  const destination = path.join(data, "projects/bare-e2e-clone");
  await connect(page, await startHost(data));
  await openClone(page, `file://${bare}`, destination);
  await expect(page.getByText(/Cloned bare-e2e-clone/)).toBeVisible();
  await expect.poll(() => existsSync(path.join(destination, "README.md"))).toBe(true);
  expect(readFileSync(path.join(destination, "README.md"), "utf8")).toBe("hello from bare repo\n");
  await expect(page.locator("[data-draft-project-trigger]")).toContainText("bare-e2e-clone");
  expect(readFileSync(path.join(data, "projects.json"), "utf8")).toContain(destination);
});

test("refused URLs and non-empty destinations show reasons without registering projects", async ({ page }) => {
  const data = path.join(scratch, "data-refusal");
  const host = await startHost(data);
  await connect(page, host);
  const bad = path.join(data, "projects/bad-url");
  const palette = await openClone(page, "ext::sh -c touch /tmp/should-never-exist", bad);
  await expect(page.getByText(/invalid repository URL/i)).toBeVisible();
  await expect(palette.getByRole("combobox")).toBeVisible();
  expect(existsSync(bad)).toBe(false);
  await page.keyboard.press("Escape");
  const nonempty = path.join(data, "projects/non-empty-dir");
  mkdirSync(nonempty, { recursive: true });
  writeFileSync(path.join(nonempty, "keep.txt"), "keep\n");
  await openClone(page, "https://example.invalid/non-empty-dir.git", nonempty);
  await expect(page.getByText(/not empty|already exists/i)).toBeVisible();
  expect(readFileSync(path.join(nonempty, "keep.txt"), "utf8")).toBe("keep\n");
  const projectsFile = path.join(data, "projects.json");
  expect(existsSync(projectsFile) ? readFileSync(projectsFile, "utf8") : "").not.toMatch(/bad-url|non-empty-dir/);
});

test("cancel removes an in-progress partial clone", async ({ page }) => {
  const data = path.join(scratch, "data-cancel");
  const bin = path.join(scratch, "bin");
  const ready = path.join(scratch, "cancel-git.ready");
  mkdirSync(bin, { recursive: true });
  writeFileSync(path.join(bin, "git"), `#!/bin/sh\nmkdir .git\nprintf ready > '${ready}'\nprintf 'Receiving objects:  42%% (2/5)\\r' >&2\nexec sleep 300\n`, { mode: 0o755 });
  await connect(page, await startHost(data, bin));
  const dest = path.join(data, "projects/slow-repo");
  await openClone(page, "https://example.invalid/acme/slow-repo.git", dest);
  await expect.poll(() => existsSync(ready), { timeout: 10_000 }).toBe(true);
  await expect(page.getByText(/Cloning slow-repo/)).toBeVisible();
  await expect(page.getByText(/Receiving objects|42%/)).toBeVisible();
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(page.getByText(/Cancelled cloning slow-repo/)).toBeVisible();
  await expect.poll(() => existsSync(dest)).toBe(false);
  const projectsFile = path.join(data, "projects.json");
  expect(existsSync(projectsFile) ? readFileSync(projectsFile, "utf8") : "").not.toMatch(/slow-repo/);
});
