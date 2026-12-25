// Sharing by link against a real goat2-host: a person reviews and shares in the page, a guest in another browser profile reads
// the redacted copy at the guests' own address, and ending the link closes it. Needs target/debug/goat2-host
// (cargo build -p goat2-host). GOAT2_ARTIFACT_SHOTS names a folder for the evidence captures.
import { expect, test } from "@playwright/test";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";
import { createInterface } from "node:readline";
import { cleanHostTestEnv } from "../../desktop/src/test-fixtures/cleanTestEnv.ts";

const repo = resolve(process.cwd(), "../..");
const root = resolve(homedir(), ".cache/goat2/scratch/artifact-share-e2e");
const token = "artifact-share-test";
const SHOTS = process.env.GOAT2_ARTIFACT_SHOTS ?? "e2e/.results/artifacts-share-real";
const TEXT = "# Release notes\n\n- Faster first request\n\nBuilt from " + homedir() + "/work/api-server on Monday.\n";
const PAGE = "<!doctype html><title>Page</title><style>body{font:16px system-ui;padding:32px}</style><h1>Throughput</h1><p id=v>waiting</p><script>goat.ai.complete('x').catch(e=>{document.getElementById('v').textContent=e.message})</script>";

test("real goat2-host: a guest reads the reviewed copy until the link ends", async ({ page, browser, baseURL }) => {
  // discipline-allow: test-fixed-sleep the test's own ceiling for a real host, nothing waits for it
  test.setTimeout(120_000);
  const run = resolve(root, "run-" + String(process.pid));
  mkdirSync(run, { recursive: true });
  const host = spawn(resolve(repo, "target/debug/goat2-host"), [], {
    cwd: repo, stdio: ["pipe", "pipe", "ignore"],
    env: cleanHostTestEnv({ GOAT2_DATA_DIR: resolve(run, "data"), GOAT2_HOST_PORT: "0", GOAT2_HOST_TOKEN: token, GOAT2_DEV_ALLOWED_ORIGINS: new URL(baseURL!).origin }),
  });
  let socket: WebSocket | undefined;
  try {
    const lines = createInterface({ input: host.stdout! });
    const [line] = await Promise.race([
      once(lines, "line") as Promise<[string]>,
      once(host, "exit").then(() => { throw new Error("Host exited before readiness"); }),
    ]);
    lines.close();
    host.stdout!.resume();
    const { wsUrl } = JSON.parse(line) as { wsUrl: string };
    socket = new WebSocket(wsUrl + "?token=" + encodeURIComponent(token));
    await once(socket, "open");
    const pending = new Map<string, (frame: { ok?: boolean; error?: unknown }) => void>();
    socket.addEventListener("message", (event) => {
      const frame = JSON.parse(String(event.data)) as { reqId?: string };
      pending.get(String(frame.reqId))?.(frame);
    });
    let n = 0;
    const command = async (frame: Record<string, unknown>) => {
      const reqId = "r" + String(++n);
      const answer = new Promise<{ ok?: boolean; error?: unknown }>((done) => { pending.set(reqId, done); });
      socket!.send(JSON.stringify({ reqId, clientRequestId: reqId, ...frame }));
      const result = await answer;
      if (!result.ok) throw new Error(String(frame.type) + ": " + JSON.stringify(result.error));
    };
    await command({ type: "client_settings_update", patch: { onboardingCompletedAt: new Date().toISOString() } });
    await command({ type: "artifact_create", title: "Throughput", kind: "html", text: PAGE });
    await command({ type: "artifact_create", title: "Release notes", kind: "markdown", text: TEXT });

    await page.setViewportSize({ width: 1280, height: 860 });
    await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
    await page.goto("/?host=" + encodeURIComponent(wsUrl) + "&token=" + encodeURIComponent(token));
    await page.getByRole("button", { name: "Continue without signing in" }).click({ timeout: 60_000 });
    await page.locator('[data-rail-dest="artifacts"] .artifact-rail-item').click({ timeout: 20_000 });
    const share = async (title: string) => {
      const row = page.locator("[data-artifact-row]").filter({ hasText: title }).first();
      await row.click();
      await page.locator("[data-artifact-share]").click();
      const dialog = page.locator("[data-artifact-share-dialog]");
      await expect(dialog.locator("[data-artifact-share-review]")).toBeVisible();
      await expect(dialog.locator("[data-artifact-share-address]")).toHaveAttribute("data-artifact-share-address", "this_machine");
      await dialog.locator("[data-artifact-share-create]").click();
      await expect(dialog.locator("[data-artifact-share-link]")).toHaveCount(1);
      return await page.evaluate(() => navigator.clipboard.readText());
    };

    const link = await share("Release notes");
    await expect(page.locator("[data-artifact-share-review]")).toHaveAttribute("data-artifact-share-review", "1");
    for (const scheme of ["light", "dark"] as const) {
      const guest = await browser.newContext({ baseURL: baseURL!, colorScheme: scheme, viewport: { width: 900, height: 640 } });
      const reading = await guest.newPage();
      // The click a mail or a chat would make: from a page of another site.
      await reading.goto("/?fake=hosted-all-offline");
      await reading.evaluate((url) => { const a = document.body.appendChild(document.createElement("a")); a.href = url; a.click(); }, link);
      await expect(reading.locator("pre")).toContainText("Faster first request");
      const seen = await reading.content();
      expect(seen).not.toContain(homedir());
      await reading.screenshot({ path: `${SHOTS}/${scheme}-guest-text.png` });
      await guest.close();
    }
    await page.locator("[data-artifact-share-end]").click();
    await expect(page.locator("[data-artifact-share-link]")).toHaveCount(0);
    const late = await (await browser.newContext()).newPage();
    await late.goto(link);
    await expect(late.locator(".message h1")).toHaveText("This link doesn't open anything");
    await late.screenshot({ path: SHOTS + "/light-guest-ended.png" });
    await page.keyboard.press("Escape");

    // A page runs in its own locked frame, where no model answers.
    const drawn = await share("Throughput");
    const viewer = await (await browser.newContext({ viewport: { width: 900, height: 640 } })).newPage();
    await viewer.goto(drawn);
    await expect(viewer.frameLocator("iframe").locator("#v")).toHaveText("no_live_channel");
    await viewer.screenshot({ path: SHOTS + "/light-guest-page.png" });
  } finally {
    socket?.close();
    host.stdin!.end();
    host.kill("SIGTERM");
    if (host.exitCode === null && host.signalCode === null) await once(host, "exit");
    rmSync(run, { recursive: true, force: true });
  }
});
