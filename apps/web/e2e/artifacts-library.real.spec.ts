// The artifact library against a real goat2-host: the store's own pages, order, counts, rules and previews, as the page
// shows them. Needs target/debug/goat2-host (cargo build -p goat2-host).
import { expect, test } from "@playwright/test";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { resolve } from "node:path";
import { createInterface } from "node:readline";

const repo = resolve(process.cwd(), "../..");
const root = resolve(homedir(), ".cache/goat2/scratch/artifact-library-e2e");
const token = "artifact-library-test";
/** More than three pages of the page's 40. */
const COUNT = 130;
/** Titles whose order depends on the store's title form: case, width, composition, and characters outside the BMP. */
const TITLES = ["Zebra notes", "apple plan", "Apple Report", "Ａｐｐｌｅ wide", "배포 계획", "배포 보고서".normalize("NFD"), "Éclair design", "eclair guide", "\u{1F600} smile", "\uFFFD mark"];

test("real goat2-host: pages, order, counts, archive, purpose, opened and previews", async ({ page, baseURL }) => {
  // discipline-allow: test-fixed-sleep the test's own ceiling for a real host, nothing waits for it
  test.setTimeout(180_000);
  const origin = new URL(baseURL!).origin;
  const run = resolve(root, "run-" + String(process.pid) + "-" + String(Date.now()));
  const work = resolve(run, "project");
  mkdirSync(work, { recursive: true });
  execFileSync("git", ["init", "-q", work]);
  const host = spawn(resolve(repo, "target/debug/goat2-host"), [], {
    cwd: repo, stdio: ["pipe", "pipe", "ignore"],
    env: { ...process.env, GOAT2_DATA_DIR: resolve(run, "data"), GOAT2_HOST_PORT: "0", GOAT2_HOST_TOKEN: token, GOAT2_DEV_ALLOWED_ORIGINS: origin },
  });
  let socket: WebSocket | undefined;
  try {
    const lines = createInterface({ input: host.stdout! });
    const [line] = await Promise.race([
      once(lines, "line") as Promise<[string]>,
      once(host, "exit").then(() => { throw new Error("Host exited before readiness"); }),
      // discipline-allow: test-fixed-sleep fails a real host that never gets ready; the test goes on at its first line
      new Promise<never>((_, reject) => { setTimeout(() => reject(new Error("Host readiness timed out")), 20_000); }),
    ]);
    lines.close();
    host.stdout!.resume();
    const { wsUrl } = JSON.parse(line) as { wsUrl: string };
    socket = new WebSocket(wsUrl + "?token=" + encodeURIComponent(token));
    await once(socket, "open");
    const pending = new Map<string, (frame: Record<string, unknown>) => void>();
    socket.addEventListener("message", (event) => {
      const frame = JSON.parse(String(event.data)) as Record<string, unknown>;
      pending.get(String(frame.reqId))?.(frame);
    });
    let n = 0;
    const command = async (frame: Record<string, unknown>) => {
      const reqId = "r" + String(++n);
      const answer = new Promise<Record<string, unknown>>((done) => { pending.set(reqId, done); });
      socket!.send(JSON.stringify({ reqId, clientRequestId: reqId, ...frame }));
      const result = await answer;
      if (!result.ok) throw new Error(String(frame.type) + ": " + JSON.stringify(result.error));
      return result.value as Record<string, never>;
    };
    // Past the welcome popup a new data folder starts with.
    await command({ type: "client_settings_update", patch: { onboardingCompletedAt: new Date().toISOString() } });
    const project = await command({ type: "create_project", title: "Library project", workspaceRoot: work });
    const projectId = (project.projectCreated as { id: string }).id;
    for (let i = 0; i < COUNT; i += 1) {
      const title = TITLES[i] ?? "Item " + String(i).padStart(3, "0");
      const kind = i % 3 === 0 ? "html" : "markdown";
      await command({ type: "artifact_create", title, kind, text: kind === "html" ? "<h1>" + title + "</h1><script>nope()</script><p>Body " + String(i) + "</p>" : "# " + title + "\n\nBody " + String(i), ...(i % 2 === 0 ? { projectId } : {}) });
    }
    const facets = (await command({ type: "artifact_facets" })).artifactFacets as { total: number; byPurpose: { value: string; count: number }[] };
    expect(facets.total).toBe(COUNT);

    const asked: { type: string; cursor?: string; view?: string }[] = [];
    page.on("websocket", (ws) => ws.on("framesent", ({ payload }) => {
      const frame = JSON.parse(String(payload)) as { type: string };
      if (frame.type.startsWith("artifact_")) asked.push(frame);
    }));
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/?host=" + encodeURIComponent(wsUrl) + "&token=" + encodeURIComponent(token));
    // A new data folder starts with the sign-in offer, and may show more first-run steps after it.
    const rail = page.locator('[data-rail-dest="artifacts"] .artifact-rail-item');
    await page.getByRole("button", { name: "Continue without signing in" }).click({ timeout: 60_000 });
    await rail.click({ timeout: 20_000 });
    const library = page.locator("[data-artifacts-library]");
    const names = library.locator("[data-artifact-row] .library-entry-name");
    const count = page.locator("[data-artifacts-count]");
    await expect(count).toHaveText(String(COUNT));
    await expect(names.first()).toHaveText("Item " + String(COUNT - 1).padStart(3, "0"));
    // The store's preview text: no markup, no script.
    await expect(library.locator('[data-library-preview="text"]').first()).toContainText("Body " + String(COUNT - 1));
    await expect(library).not.toContainText("nope()");
    for (const { value, count: some } of facets.byPurpose) await expect(page.locator('[data-library-choice="purpose:' + value + '"] .library-choice-count')).toHaveText(String(some));
    await expect(page.locator(".library-choice").filter({ hasText: "Library project" })).toContainText(String(COUNT / 2));

    // Every page once, in the store's own title order, which is also the order live changes are placed by.
    await page.locator("[data-library-layout=list]").click();
    await page.locator("[data-library-sort]").selectOption("title");
    const expected: string[] = [];
    for (let cursor: string | undefined; ;) {
      const answer = (await command({ type: "artifact_query", sort: "title", limit: 60, ...(cursor ? { cursor } : {}) })).artifactQuery as { items: { title: string }[]; nextCursor?: string };
      expected.push(...answer.items.map((item) => item.title));
      cursor = answer.nextCursor;
      if (!cursor) break;
    }
    expect(expected).toHaveLength(COUNT);
    const items = library.locator("[data-library-items]");
    const seen = new Map<number, string>();
    for (let i = 0; i < 40 && seen.size < COUNT; i += 1) {
      for (const [at, title] of await library.locator("[data-library-item]").evaluateAll((all) => all.map((el): [number, string] => [Number(el.getAttribute("aria-posinset")), el.querySelector(".library-entry-name")!.textContent!]))) seen.set(at, title);
      await items.evaluate((el) => { el.scrollTop += 500; });
      await page.waitForTimeout(100);
    }
    expect([...seen.entries()].sort((a, b) => a[0] - b[0]).map(([, title]) => title)).toEqual(expected);
    expect(asked.filter((frame) => frame.type === "artifact_list")).toEqual([]);

    // A live change goes where the store has it.
    await items.evaluate((el) => { el.scrollTop = 0; });
    const created = (await command({ type: "artifact_create", title: "ＡＰＰＬＥ q", kind: "markdown", text: "x" })).artifactWrite as { artifact: { artifactId: string } };
    const firstPage = (await command({ type: "artifact_query", sort: "title", limit: 8 })).artifactQuery as { items: { title: string }[] };
    await expect.poll(async () => (await names.allTextContents()).slice(0, 8)).toEqual(firstPage.items.map((item) => item.title));
    await expect(count).toHaveText(String(COUNT + 1));

    // Search as the store does it, in any order and any composition.
    await page.locator("[data-artifacts-search]").fill("보고서 배포");
    await expect(count).toHaveText("1");
    await page.locator("[data-artifacts-search]").fill("apple q");
    await expect(names).toHaveText(["ＡＰＰＬＥ q"]);

    // In contents, a word is found by its beginning, in the text the titles do not have.
    await page.locator("[data-library-search-in]").selectOption("content");
    await page.locator("[data-artifacts-search]").fill("bod 77");
    await expect(names).toHaveText(["Item 077"]);
    await expect(count).toHaveText("1");
    await page.locator("[data-artifacts-search]").fill("nope");
    await expect(page.locator("[data-library-empty]")).toBeVisible();
    await page.locator("[data-library-search-in]").selectOption("title");
    await page.locator("[data-artifacts-search]").fill("apple q");
    await expect(names).toHaveText(["ＡＰＰＬＥ q"]);

    // Purpose, archive and opened, each read back from the store.
    const row = library.locator(".library-entry").first();
    const stored = async () => ((await command({ type: "artifact_get", artifactId: created.artifact.artifactId })).artifactDetail as { artifact: Record<string, unknown> }).artifact;
    await row.hover();
    await row.locator("[data-artifact-quick-trigger]").click();
    await row.locator("[data-artifact-purpose]").selectOption("guide");
    await expect(row).toContainText("Guide");
    expect(await stored()).toMatchObject({ purpose: "guide", purposeSource: "person" });
    await row.locator("[data-artifact-row]").click();
    await expect(page.locator("[data-artifact-viewer] [data-artifact-title]")).toHaveText("ＡＰＰＬＥ q");
    await expect.poll(async () => typeof (await stored()).lastOpenedAtMs).toBe("number");
    await page.locator("[data-artifacts-back]").click();
    await expect(page.locator('[data-library-choice="view:opened"] .library-choice-count')).toHaveText("1");
    await library.locator("[data-library-current] button").first().focus();
    await page.keyboard.press("e");
    await expect(page.locator("[data-library-empty]")).toBeVisible();
    expect(typeof (await stored()).archivedAtMs).toBe("number");
    await page.locator("[data-library-undo]").click();
    await expect(names).toHaveText(["ＡＰＰＬＥ q"]);
    expect((await stored()).archivedAtMs).toBeUndefined();
  } finally {
    socket?.close();
    host.kill("SIGTERM");
    // discipline-allow: test-fixed-sleep bounds the wait for a real host's exit before its folder is removed
    await Promise.race([once(host, "exit"), new Promise((done) => { setTimeout(done, 5_000); })]);
    rmSync(run, { recursive: true, force: true });
  }
});
