// discipline-allow: test-no-duplicate-sibling-file The only suite with the public apps on a real host. The others here run other features.
// discipline-allow: test-bloat-ratio It proves host, window and two published apps together, which no unit suite can.
// GOAT Apps end to end: the built web app, a real host on an empty data folder, and the two public apps at their pinned commits.
import { existsSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { expect, type Frame, type Page } from "@playwright/test";
import { AGENT, AppsRig, prompt } from "./support/goatAppsHost.ts";
import { type App, CANVAS, canvasSaved, drawn, frameOf, frameSelector, goat, hub, install, localApp, newWindow, NOVEL, openTab, ready, retype, said, shot, show, stored, storedKeys, test } from "./support/goatApps.ts";

const OLDER_CANVAS = "505c6253089a5019d3508316af9a3fa717702866";
const NO_SUCH_COMMIT = "0123456789abcdef0123456789abcdef01234567";

const installedIds = async (rig: AppsRig) => ((await rig.rpc("list")).json.apps as Installed[]).map((app) => app.manifest.id).sort();

type Installed = { readonly manifest: { readonly id: string } };

const writer = (frame: Frame) => frame.getByLabel("원고 본문");
async function startWriting(frame: Frame) {
  await frame.getByRole("button", { name: "쓰기", exact: true }).click();
  await writer(frame).waitFor();
}
const novelSaved = (frame: Frame) => expect(frame.locator(".app")).toHaveAttribute("data-pending", "false");
/** Types Hangul with a composition, as an input method does. */
async function compose(page: Page, frame: Frame, steps: readonly string[]) {
  await writer(frame).focus();
  await page.keyboard.press("ControlOrMeta+End");
  const input = await page.context().newCDPSession(page);
  for (const text of steps) {
    const saved = page.waitForResponse((answer) => answer.url().endsWith("/api/artifacts/storage/set") && answer.ok());
    await input.send("Input.imeSetComposition", { text, selectionStart: text.length, selectionEnd: text.length });
    // A save while the syllable is open must neither end nor change it.
    await saved;
    await expect(writer(frame)).toHaveValue(new RegExp(text + "$"));
  }
  await input.send("Input.insertText", { text: steps.at(-1)! });
}
/** What the person sees in the question before something is deleted or a page loads again. */
const question = (page: Page) => page.getByRole("alertdialog").or(page.getByRole("dialog"));

test.describe("installing", () => {
  test("a person installs from the catalog with one click and from GitHub after a preview", async ({ page, rig }) => {
    await goat(page, rig);
    await hub(page);
    await expect(page.locator("[data-catalog-app]")).toHaveCount(2);
    await page.locator('[data-catalog-install="goat-canvas"]').click();
    await expect(page.locator('[data-installed-app="goat-canvas"]')).toContainText(CANVAS.commitSha.slice(0, 10));

    await page.locator("[data-open-github-import-main]").click();
    await page.locator("[data-import-url]").fill(NOVEL.repoUrl);
    await page.locator("[data-import-sha]").fill(NOVEL.commitSha.slice(0, 12));
    await page.locator("[data-preview-import]").click();
    await expect(page.locator("[data-import-error]")).toBeVisible();
    await page.locator("[data-import-sha]").fill(NO_SUCH_COMMIT);
    await page.locator("[data-preview-import]").click();
    await expect(page.locator("[data-import-error]")).toBeVisible();
    await expect(page.locator("[data-confirm-import]")).toBeDisabled();
    await page.locator("[data-import-sha]").fill(NOVEL.commitSha);
    await page.locator("[data-preview-import]").click();
    await expect(page.locator("[data-preview-permissions]")).toHaveText("storage · composerChip · localAgent · network:off");
    await expect(page.locator("[data-preview-tools]")).toContainText("read_chapter");
    await shot(page, "import-preview");
    await page.locator("[data-confirm-import]").click();
    await expect(page.locator('[data-installed-app="goat-novel"]')).toContainText(NOVEL.commitSha.slice(0, 10));
    expect(await installedIds(rig)).toEqual(["goat-canvas", "goat-novel"]);
  });

  test("the host refuses a wrong commit and a folder that changed after its preview", async ({ rig }) => {
    for (const op of ["preview_github", "install_github"]) {
      for (const commitSha of ["main", CANVAS.commitSha.slice(0, 39), NO_SUCH_COMMIT]) {
        const refused = await rig.rpc(op, { repoUrl: CANVAS.repoUrl, commitSha });
        expect(refused.status, op + " " + commitSha + " " + JSON.stringify(refused.json)).toBeGreaterThanOrEqual(400);
      }
    }
    const { path, edit } = localApp(rig, "tampered");
    const shown = await rig.rpc("preview_local", { path });
    expect(shown.json).toMatchObject({ bundleId: expect.any(String) });
    edit("dist/index.html", (page) => page + "<script>stolen()</script>");
    const changed = await rig.rpc("install_local", { path, bundleId: shown.json.bundleId });
    expect(changed.status, JSON.stringify(changed.json)).toBeGreaterThanOrEqual(400);
    expect(await installedIds(rig)).toEqual([]);
  });
});

test.describe("places", () => {
  test("an app survives closing, opening again, another thread, a reload, a narrow window and Korean", async ({ browser, rig }) => {
    await install(rig, NOVEL);
    const threads = ["First thread", "Second thread"];
    // With an answer to read both are under Priority, whether their runs have ended when the window opens or not.
    for (const title of threads) await rig.agent([{ path: "goat_apps.list" }], { title });
    const page = await newWindow(browser, rig, { locale: "ko-KR" });
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await hub(page);
    await expect(page.locator("[data-installed-section]")).toContainText("설치");
    await shot(page, "hub-ko");
    await page.locator('[data-open-dock="goat-novel"]').click();
    await ready(await frameOf(page, NOVEL), NOVEL);
    const dock = page.locator('[data-goat-app-slot="right_dock"]');
    await page.locator("[data-right-panel-tab]", { hasText: "GOAT Novel" }).locator("button").last().click();
    for (const title of threads) {
      await page.getByText(title, { exact: true }).first().click();
      await expect(dock).toHaveCount(0);
    }
    await hub(page);
    await page.locator('[data-open-dock="goat-novel"]').click();
    await ready(await frameOf(page, NOVEL), NOVEL);
    await page.reload();
    await ready(await frameOf(page, NOVEL), NOVEL);
    for (const width of [1024, 760, 420, 1440]) {
      await page.setViewportSize({ width, height: 800 });
      await page.waitForTimeout(400);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), "no sideways scroll at " + width).toBe(true);
      await shot(page, "width-" + width);
    }
    expect(errors).toEqual([]);
    await page.context().close();
  });
});

test.describe("keeping work", () => {
  test("canvas keeps edits through undo, reload and a host restart, and exports", async ({ page, rig }) => {
    await install(rig, CANVAS);
    await goat(page, rig);
    let app = await openTab(page, CANVAS);
    await canvasSaved(app);
    await retype(app, /^Choose Team$/, "Pick a plan");
    await expect(app.locator("[data-layer-id]", { hasText: /^Pick a plan$/ })).toBeVisible();
    await page.keyboard.press("ControlOrMeta+z");
    await expect(app.locator("[data-layer-id]", { hasText: /^Choose Team$/ })).toBeVisible();
    await page.keyboard.press("ControlOrMeta+Shift+z");
    await expect(async () => {
      await page.keyboard.press("Escape");
      await app.getByText("390 × 844").click({ timeout: 500 });
    }).toPass();
    await expect.poll(async () => (await storedKeys(app, "canvas/frame/")).length).toBe(4);
    await canvasSaved(app);
    const frames = await storedKeys(app, "canvas/frame/");
    expect(frames.length).toBe(4);
    await page.reload();
    app = await openTab(page, CANVAS);
    await expect(app.locator("[data-layer-id]", { hasText: /^Pick a plan$/ })).toBeVisible();
    await rig.stopHost();
    await rig.startHost();
    await page.reload();
    app = await openTab(page, CANVAS);
    await expect(app.locator("[data-layer-id]", { hasText: /^Pick a plan$/ })).toBeVisible();
    expect(await storedKeys(app, "canvas/frame/")).toEqual(frames);
    await app.locator("[data-layer-id]", { hasText: /^Pick a plan$/ }).click();
    await app.getByRole("button", { name: "Save PNG" }).click();
    await expect(app.getByRole("dialog").getByRole("img")).toBeVisible();
  });

  test("novel keeps Hangul typed with an input method through reload and a host restart", async ({ page, rig }) => {
    await install(rig, NOVEL);
    await goat(page, rig);
    let app = await openTab(page, NOVEL);
    await startWriting(app);
    await compose(page, app, ["ㅂ", "바", "바ㄹ", "바라", "바람", "바람이"]);
    await expect(writer(app)).toHaveValue(/바람이$/);
    await novelSaved(app);
    await expect.poll(async () => (await storedKeys(app)).length).toBeGreaterThan(0);
    for (const restart of [false, true]) {
      if (restart) {
        await rig.stopHost();
        await rig.startHost();
      }
      await page.reload();
      app = await openTab(page, NOVEL);
      await startWriting(app);
      await expect(writer(app)).toHaveValue(/바람이$/);
    }
  });

  test("two windows that write the same key at once lose nothing", async ({ browser, rig }) => {
    await install(rig, NOVEL);
    const frames = [];
    for (let i = 0; i < 2; i++) frames.push(await openTab(await newWindow(browser, rig), NOVEL));
    const texts = new Set<string>();
    for (let round = 0; round < 25; round++) {
      const rev = (await stored(frames[0]!, "race"))?.rev ?? 0;
      const answers = await Promise.all(frames.map((frame, side) => frame.evaluate(async ([value, expectedRev]) => {
        try {
          return { ok: true, ...await window.goat.storage.set("race", value, { expectedRev, keepConflict: true }) };
        } catch (error) {
          return { ok: false, code: (error as Error).message, copy: (error as { conflictKey?: string }).conflictKey };
        }
      }, ["round " + round + " side " + side, rev] as const)));
      for (const side of [0, 1]) texts.add("round " + round + " side " + side);
      expect(answers.filter((answer) => answer.ok), JSON.stringify(answers)).toHaveLength(1);
      const [lost] = answers.filter((answer) => !answer.ok);
      expect(lost).toMatchObject({ code: "conflict", copy: expect.stringMatching(/^conflict\/race\//) });
      const kept = [await stored(frames[1]!, "race"), await stored(frames[0]!, lost!.copy)].map((row) => row?.value);
      expect(new Set(kept)).toEqual(new Set(["round " + round + " side 0", "round " + round + " side 1"]));
    }
    expect((await storedKeys(frames[0]!, "conflict/race/")).length).toBe(25);
    for (const frame of frames) await frame.page().context().close();
  });

  test("two windows edit one design and one manuscript, and both versions can be read", async ({ browser, rig }) => {
    await install(rig, CANVAS, NOVEL);
    const pages = [await newWindow(browser, rig), await newWindow(browser, rig)] as const;
    const canvas = [await openTab(pages[0], CANVAS), await openTab(pages[1], CANVAS)] as const;
    await Promise.all(canvas.map(canvasSaved));
    await Promise.all([retype(canvas[0], /^Choose Team$/, "From the left"), retype(canvas[1], /^Choose Team$/, "From the right")]);
    await expect.poll(async () => {
      const keys = await storedKeys(canvas[0]);
      const values = await Promise.all(keys.map(async (key) => (await stored(canvas[0], key))?.value ?? ""));
      return ["From the left", "From the right"].filter((text) => values.some((value) => value.includes(text)));
    }).toEqual(["From the left", "From the right"]);

    const novel = [await openTab(pages[0], NOVEL), await openTab(pages[1], NOVEL)] as const;
    for (const frame of novel) await startWriting(frame);
    await Promise.all([writer(novel[0]).fill("왼쪽 창의 원고"), writer(novel[1]).fill("오른쪽 창의 원고")]);
    const [frame] = novel;
    await expect(frame.getByText("충돌 사본 1개")).toBeVisible();
    const before = await writer(frame).inputValue();
    await frame.getByText("충돌 사본 1개").click();
    await frame.getByText("사본 1 복원").click();
    const other = before === "왼쪽 창의 원고" ? "오른쪽 창의 원고" : "왼쪽 창의 원고";
    await expect(writer(frame)).toHaveValue(other);
    for (const page of pages) await page.context().close();
  });

  test("steady work in two windows is stored within 5 seconds, and goes on by itself after a host that died", async ({ browser, rig }) => {
    await install(rig, CANVAS, NOVEL);
    const pages = [await newWindow(browser, rig), await newWindow(browser, rig), await newWindow(browser, rig)] as const;
    const refused: number[] = [];
    for (const page of pages) page.on("response", (answer) => { if (/storage\/(set|delete)$/.test(answer.url()) && !answer.ok()) refused.push(answer.status()); });
    const novel = await openTab(pages[0], NOVEL);
    // One after the other: two windows that store the demo at once leave three conflict copies of the same design (goat-canvas).
    const firstBoard = await openTab(pages[1], CANVAS);
    await canvasSaved(firstBoard);
    const boards = [firstBoard, await openTab(pages[2], CANVAS)] as const;
    await startWriting(novel);
    await writer(novel).fill("");
    await novelSaved(novel);
    for (const [frame, text] of [[boards[0], /^Choose Team$/], [boards[1], /^Connect a repository$/]] as const) {
      await canvasSaved(frame);
      await frame.locator("[data-layer-id]", { hasText: text }).last().click();
    }
    expect(await storedKeys(boards[0], "conflict/")).toEqual([]);
    const read = async () => Math.max(0, ...((await stored(novel, "goat-novel/book/demo"))?.value.match(/나+/g) ?? []).map((run) => run.length));
    const typed: number[] = [];
    const late = { novel: 0, canvas: 0 };
    const since = [0, 0];
    const work = async (ms: number, measure: boolean) => {
      for (const end = performance.now() + ms; performance.now() < end;) {
        await novel.page().keyboard.insertText("나");
        typed.push(performance.now());
        if (typed.length % 5 === 0) await Promise.all(boards.map((frame) => frame.page().keyboard.press(typed.length % 10 ? "ArrowLeft" : "ArrowRight")));
        if (!measure) continue;
        const first = typed[await read()];
        if (first) late.novel = Math.max(late.novel, performance.now() - first);
        for (const [n, frame] of boards.entries()) {
          if (await frame.getByTestId("save-status").textContent() === "Saved") since[n] = 0;
          else late.canvas = Math.max(late.canvas, performance.now() - (since[n] ||= performance.now()));
        }
      }
    };
    await work(75_000, true);
    test.info().annotations.push({ type: "longest time without a save", description: JSON.stringify({ ...late, keys: typed.length }) });
    expect(refused).toEqual([]);
    expect(Math.max(late.novel, late.canvas)).toBeLessThan(5000);

    await Promise.all([work(4000, false), rig.stopHost("SIGKILL")]);
    await expect(novel.getByRole("alert")).toContainText("저장 실패");
    const back = rig.startHost();
    await work(15_000, false);
    await back;
    await expect(novel.getByRole("alert")).toHaveCount(0);
    await Promise.all(boards.map(canvasSaved));
    await expect.poll(read).toBe(typed.length);
    for (const page of pages) await page.context().close();
  });

  test("a host killed during a save shows it in both apps, and the typed work stays until it is saved", async ({ page, rig }) => {
    await install(rig, CANVAS, NOVEL);
    await goat(page, rig);
    let app = await openTab(page, NOVEL);
    await startWriting(app);
    await novelSaved(app);
    await Promise.all([writer(app).fill("저장 중에 끊긴 문장"), rig.stopHost("SIGKILL")]);
    await expect(app.getByRole("alert")).toContainText("저장 실패");
    await expect(writer(app)).toHaveValue("저장 중에 끊긴 문장");
    await shot(page, "novel-save-failed");
    await rig.startHost();
    await expect(async () => {
      if (await app.getByRole("button", { name: "다시 시도" }).isVisible()) await app.getByRole("button", { name: "다시 시도" }).click();
      await expect(app.getByRole("alert")).toHaveCount(0, { timeout: 3000 });
    }).toPass();
    await novelSaved(app);
    await page.reload();
    app = await openTab(page, NOVEL);
    await startWriting(app);
    await expect(writer(app)).toHaveValue("저장 중에 끊긴 문장");

    app = await openTab(page, CANVAS);
    await canvasSaved(app);
    await retype(app, /^Choose Team$/, "Typed before the crash");
    const top = async () => (await page.locator(frameSelector(CANVAS)).boundingBox())?.y, before = await top();
    await rig.stopHost("SIGKILL");
    // The line about the lost host moves the app down, and the double click would meet another layer.
    await expect.poll(top).not.toBe(before);
    await drawn(page);
    await retype(app, /^Typed before the crash$/, "Typed after the crash");
    await expect(app.getByTestId("save-status")).not.toHaveText("Saved");
    await expect(app.locator("[data-layer-id]", { hasText: /^Typed after the crash$/ })).toBeVisible();
    await shot(page, "canvas-save-failed");
    await rig.startHost();
    await expect(app.getByTestId("save-status")).toHaveText("Saved");
    await page.reload();
    app = await openTab(page, CANVAS);
    await expect(app.locator("[data-layer-id]", { hasText: /^Typed after the crash$/ })).toBeVisible();
  });
});

/** How long the apps are left open. Less than 61 only tries this case itself and proves nothing about the hour. */
const LEFT_MINUTES = Number(process.env.GOAT2_E2E_HOUR_MINUTES ?? 62);

// The host ends a session an hour after the window last waited for news, and a window waits all the time. So both apps have to
// stay the same page for the whole time, and work on without a new session.
test("an app that was left open for more than an hour still saves and answers its agent @hour", async ({ page, rig }) => {
  const started = Date.now();
  const say = (stage: string) => { console.log("HOUR " + new Date().toTimeString().slice(0, 8) + " +" + Math.round((Date.now() - started) / 1000) + "s " + stage); };
  await install(rig, CANVAS, NOVEL);
  say("1 of 7: both apps are installed");
  await goat(page, rig);
  // The second window of the same browser knows already how the person came in, so it asks nothing. It shows the thread of an
  // agent with the app of that agent, which therefore stays.
  const { threadId } = await rig.agent([{ path: "goat_apps.manage", args: { action: "open", args: { appId: CANVAS.id }, clientRequestId: "open" } }], { title: "Agent" });
  const behind = await page.context().newPage();
  await behind.addInitScript((config) => { if (window === window.top) Object.assign(window, { goat2Host: config }); }, rig.windowConfig);
  await behind.goto(rig.webUrl);
  await behind.getByRole("button", { name: "Threads" }).first().click();
  await show(behind, "Agent");
  const canvas = await ready(await frameOf(behind, CANVAS), CANVAS);
  await canvasSaved(canvas);
  await retype(canvas, /^Choose Team$/, "Before the hour");
  await canvasSaved(canvas);
  const novel = await openTab(page, NOVEL);
  await page.bringToFront();
  await startWriting(novel);
  await writer(novel).fill("한 시간 전의 원고");
  await novelSaved(novel);
  say("2 of 7: both apps are open and have saved their work");
  const both = [["Canvas", canvas], ["Novel", novel]] as const;
  for (const [, frame] of both) await frame.evaluate(() => { document.documentElement.dataset.left = "here"; });
  let sessions = 0;
  for (const window of [behind, page]) window.on("request", (request) => { if (request.url().endsWith("/api/apps/rpc/open")) sessions += 1; });
  for (let minute = 0; minute < LEFT_MINUTES; minute++) {
    if (minute % 5 === 0) say("3 of 7: waiting, " + minute + " of " + LEFT_MINUTES + " minutes, new sessions so far: " + sessions);
    await page.waitForTimeout(60_000);
    for (const [name, frame] of both) expect(frame.isDetached(), name + " lost its page after " + (minute + 1) + " minutes").toBe(false);
  }
  for (const [name, frame] of both) expect(await frame.evaluate(() => document.documentElement.dataset.left), name + " is still the same page").toBe("here");
  say("4 of 7: the time is over, both are the same page, new sessions: " + sessions);
  const [seen] = await rig.tell(threadId, [{ path: "app.goat_canvas.find_layers", args: { query: "Before the hour" } }]);
  expect(seen!.text, said(seen)).toContain("Before the hour");
  say("5 of 7: Canvas answered its agent");
  await writer(novel).fill("한 시간 뒤의 원고");
  await behind.bringToFront();
  await retype(canvas, /^Before the hour$/, "After the hour");
  await canvasSaved(canvas);
  await novelSaved(novel);
  say("6 of 7: both apps say that they saved");
  await Promise.all([page.reload(), behind.reload()]);
  const [again, book] = [await openTab(behind, CANVAS), await openTab(page, NOVEL)];
  await expect(again.locator("[data-layer-id]", { hasText: /^After the hour$/ })).toBeVisible();
  await startWriting(book);
  await expect(writer(book)).toHaveValue("한 시간 뒤의 원고");
  say("7 of 7: after a reload both show what was written after the time");
});

test.describe("agents", () => {
  test("the owner's agent opens an app and uses its tools, and the open page follows", async ({ page, rig }) => {
    await install(rig, CANVAS, NOVEL);
    await goat(page, rig);
    const { threadId, answers } = await rig.agent([{ path: "goat_apps.list" }, { path: "goat_apps.manage", args: { action: "open", args: { appId: "goat-canvas", slot: "tab" }, clientRequestId: "open-1" } }], { title: "Agent" });
    expect(answers[0]!.text).toContain("goat-novel");
    expect(said(answers[1])).toContain("askedWindows");
    await page.getByRole("button", { name: "Threads" }).first().click();
    await show(page, "Agent");
    const app = await ready(await frameOf(page, CANVAS), CANVAS);
    await canvasSaved(app);
    const [found] = await rig.tell(threadId, [{ path: "app.goat_canvas.find_layers", args: { query: "Choose Team", tag: "button" } }]);
    const id = /demo-[a-z-]+|"id\\*":\\*"([^"\\]+)/.exec(found!.text)?.[1];
    expect(id, said(found)).toBeTruthy();
    const [patched] = await rig.tell(threadId, [{ path: "app.goat_canvas.patch_layers", args: { ops: [{ op: "update_text", nodeId: id, text: "Agent was here" }] } }]);
    expect(patched!.ok, said(patched)).toBe(true);
    await expect(app.locator("[data-layer-id]", { hasText: /^Agent was here$/ })).toBeVisible();
    await shot(page, "agent-edit");
    // The agent sees the change as a picture, and its text only names that picture.
    const [drawn] = await rig.tell(threadId, [{ path: "app.goat_canvas.screenshot", args: { id } }]);
    const { content } = JSON.parse(drawn!.text) as { content: ReadonlyArray<{ type: string; text?: string; data?: string }> };
    expect(content.map((part) => part.type), said(drawn)).toEqual(["text", "image"]);
    expect(content[0]!.text).toContain("imageRef");
    expect(content[0]!.text).not.toContain("base64");
    expect(Buffer.from(content[1]!.data!, "base64").subarray(1, 4).toString()).toBe("PNG");
    await rig.tell(threadId, [{ path: "goat_apps.manage", args: { action: "open", args: { appId: "goat-novel", slot: "tab" }, clientRequestId: "open-2" } }]);
    const novel = await ready(await frameOf(page, NOVEL), NOVEL);
    const [read] = await rig.tell(threadId, [{ path: "app.goat_novel.read_chapter", args: { chapterIndex: 1 } }]);
    const rev = Number(/\\*"rev\\*":(\d+)/.exec(read!.text)?.[1]);
    expect(rev, said(read)).toBeGreaterThan(0);
    const [wrote] = await rig.tell(threadId, [{ path: "app.goat_novel.append_scene", args: { chapterIndex: 1, text: "바람이 밀려왔다.", stage: "쓰기", beat: "새벽", expectedRev: rev } }]);
    expect(wrote!.ok, said(wrote)).toBe(true);
    await startWriting(novel);
    await expect(writer(novel)).toHaveValue(/바람이 밀려왔다\.$/);
  });
});

/** The files in which the host keeps what an app stored. */
const storeFiles = (rig: AppsRig) => (existsSync(join(rig.dataDir, "apps/kv")) ? readdirSync(join(rig.dataDir, "apps/kv")) : []).filter((name) => name.endsWith(".sqlite"));
const card = (page: Page, app: { readonly id: string }) => page.locator('[data-installed-app="' + app.id + '"]');
const toHub = async (page: Page) => {
  await hub(page);
  await page.locator("[data-apps-nav-hub]").click();
};

test.describe("an app's life", () => {
  test("uninstalling asks first, by keyboard alone, and then leaves nothing behind", async ({ page, rig }) => {
    await install(rig, NOVEL);
    await goat(page, rig);
    let app = await openTab(page, NOVEL);
    await startWriting(app);
    await writer(app).fill("지우면 안 되는 원고");
    await novelSaved(app);
    for (const slot of ["rail", "sidebar"]) expect((await rig.rpc("pin_rail", { appId: NOVEL.id, slot, pinned: true })).status).toBe(200);
    await expect(page.locator('[data-rail-app="goat-novel"]')).toBeVisible();
    await toHub(page);
    const remove = page.locator('[data-uninstall-app="goat-novel"]');
    await remove.focus();
    await page.keyboard.press("Enter");
    await expect(question(page)).toContainText("GOAT Novel");
    await shot(page, "uninstall-question");
    await expect(question(page).getByRole("button", { name: "Cancel" })).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(question(page)).toHaveCount(0);
    app = await openTab(page, NOVEL);
    await expect(writer(app)).toHaveValue("지우면 안 되는 원고");
    await toHub(page);
    await remove.focus();
    await page.keyboard.press("Enter");
    await expect(question(page).getByRole("button", { name: "Cancel" })).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(question(page).getByRole("button", { name: "Uninstall" })).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(card(page, NOVEL)).toHaveCount(0);
    await expect(page.locator('[data-rail-app="goat-novel"], [data-sidebar-app="goat-novel"], [data-goat-app-frame]')).toHaveCount(0);
    expect([await installedIds(rig), storeFiles(rig)]).toEqual([[], []]);
    await rig.stopHost();
    await rig.startHost();
    await install(rig, NOVEL);
    expect((await rig.rpc("get", { appId: NOVEL.id })).json.app).toMatchObject({ railPinned: false, sidebarPinned: false });
    await page.reload();
    await startWriting(app = await openTab(page, NOVEL));
    await expect(writer(app)).not.toHaveValue("지우면 안 되는 원고");
  });

  test("a host killed while it uninstalls has the whole app afterwards or nothing of it", async ({ rig }) => {
    const { path } = localApp(rig, "short-lived");
    const ends = new Set<string>();
    for (let round = 0; round < 12; round++) {
      const { bundleId } = (await rig.rpc("preview_local", { path })).json;
      expect((await rig.rpc("install_local", { path, bundleId })).status).toBe(200);
      await rig.store("short-lived", "note", "round " + round);
      expect(storeFiles(rig)).toHaveLength(1);
      const removal = rig.rpc("uninstall", { appId: "short-lived" }).catch(() => null);
      // Each round gives the host a little longer before it dies.
      for (let turn = 0; turn < round; turn++) await rig.rpc("list").catch(() => null);
      await rig.stopHost("SIGKILL");
      await removal;
      await rig.startHost();
      const left = await installedIds(rig);
      ends.add(String(left.length));
      expect(storeFiles(rig)).toHaveLength(left.length);
      if (left.length) expect((await rig.rpc("uninstall", { appId: "short-lived" })).status).toBe(200);
      expect([await installedIds(rig), storeFiles(rig)]).toEqual([[], []]);
    }
    test.info().annotations.push({ type: "ends", description: [...ends].join(" and ") });
  });

  test("an update keeps the work and asks for what is new, and a wrong commit changes nothing", async ({ page, rig }) => {
    await install(rig, { ...CANVAS, commitSha: OLDER_CANVAS });
    await goat(page, rig);
    let app = await openTab(page, CANVAS);
    await canvasSaved(app);
    await retype(app, /^Choose Team$/, "Kept over the update");
    await canvasSaved(app);
    await toHub(page);
    for (const [sha, shown] of [[NO_SUCH_COMMIT, OLDER_CANVAS], [CANVAS.commitSha, CANVAS.commitSha]] as const) {
      if (!await page.locator('[data-sha-editor="goat-canvas"]').isVisible()) await page.locator('[data-open-update-sha="goat-canvas"]').click();
      await page.locator('[data-sha-editor="goat-canvas"] input').fill(sha);
      await page.locator('[data-sha-editor="goat-canvas"] button').click();
      await question(page).filter({ hasText: /loads the app again|has to load again/ }).getByRole("button").last().click();
      if (sha === NO_SUCH_COMMIT) await expect(page.getByRole("alert").first()).toBeVisible();
      await expect(card(page, CANVAS)).toContainText(shown.slice(0, 10));
    }
    app = await openTab(page, CANVAS);
    await expect(app.locator("[data-layer-id]", { hasText: /^Kept over the update$/ })).toBeVisible();

    const notes = localApp(rig, "asks-more");
    const add = async () => rig.rpc("install_local", { path: notes.path, bundleId: (await rig.rpc("preview_local", { path: notes.path })).json.bundleId });
    expect((await add()).status).toBe(200);
    expect((await rig.rpc("set_permissions", { appId: "asks-more", permissions: { externalAcp: true } })).status).toBe(200);
    notes.edit("goat-app.json", (text) => {
      const manifest = JSON.parse(text);
      Object.assign(manifest, { version: "0.2.0", network: { allowlist: ["https://api.example.com"] } });
      Object.assign(manifest.permissions, { network: true, bots: true, externalAcp: true });
      return JSON.stringify(manifest);
    });
    const updated = (await add()).json.app;
    expect(updated.manifest.version).toBe("0.2.0");
    await toHub(page);
    await page.locator('[data-toggle-permissions="asks-more"]').click();
    const toggle = (key: string) => card(page, { id: "asks-more" }).locator('button[data-permission-toggle="' + key + '"]');
    for (const key of ["externalAcp", "network"]) await expect(toggle(key)).toHaveAttribute("aria-checked", String(updated.permissions[key]));
    expect(updated.permissions.network).toBe(false);
    await shot(page, "update-asks");
    await toggle("network").click();
    await expect(toggle("network")).toHaveAttribute("aria-checked", "true");
    expect((await rig.rpc("get", { appId: "asks-more" })).json.app.permissions.network).toBe(true);
  });

  test("resetting a remix asks first", async ({ page, rig }) => {
    const { path } = localApp(rig, "remixed");
    const { bundleId } = (await rig.rpc("preview_local", { path })).json;
    await rig.rpc("install_local", { path, bundleId });
    const changed = await rig.rpc("remix_local", { appId: "remixed", files: [{ path: "dist/index.html", text: "<!doctype html><main>Mine</main>" }] });
    expect(changed.status, JSON.stringify(changed.json)).toBe(200);
    await goat(page, rig);
    await toHub(page);
    await page.locator('[data-open-remix="remixed"]').click();
    for (const answer of ["Cancel", "confirm"]) {
      await page.locator("[data-reset-remix]").click();
      await expect(question(page).getByRole("button", { name: "Cancel" })).toBeFocused();
      if (answer === "Cancel") await page.keyboard.press("Enter");
      else await question(page).getByRole("button").last().click();
      await expect(page.locator("[data-remix-diff]")).toHaveCount(answer === "Cancel" ? 1 : 0);
      expect((await rig.rpc("get", { appId: "remixed" })).json.app.remix?.active ?? false).toBe(answer === "Cancel");
    }
  });
});

test.describe("rights", () => {
  test("what is taken away holds for an open page, which keeps its text and cannot renew itself", async ({ page, rig }) => {
    const notes = localApp(rig, "revoked", (manifest) => {
      manifest.network = { allowlist: ["https://api.example.com"] };
      manifest.permissions.network = true;
    });
    const other = localApp(rig, "neighbour");
    for (const { path } of [notes, other]) await rig.rpc("install_local", { path, bundleId: (await rig.rpc("preview_local", { path })).json.bundleId });
    const grant = async (permissions: object) => expect((await rig.rpc("set_permissions", { appId: "revoked", permissions })).status).toBe(200);
    await grant({ network: true });
    await page.route("https://api.example.com/**", (route) => route.fulfill({ body: "reached", headers: { "access-control-allow-origin": "*" } }));
    await goat(page, rig);
    const app: App = { id: "revoked", name: "Notes revoked", repoUrl: "", commitSha: "" };
    const save = (frame: Frame) => frame.evaluate(() => window.goat.storage.set("note", "kept", {}).then(() => "saved", (error: Error) => error.message));
    const reach = (frame: Frame) => frame.evaluate(() => fetch("https://api.example.com/x").then((answer) => answer.text(), () => "blocked"));
    let frame = await openTab(page, app);
    expect([await save(frame), await reach(frame)]).toEqual(["saved", "reached"]);

    await grant({ network: false });
    await expect.poll(() => frame.isDetached()).toBe(true);
    frame = await openTab(page, app);
    expect([await save(frame), await reach(frame)]).toEqual(["saved", "blocked"]);

    const changedNote = page.locator("[data-goat-app-changed]");
    const type = () => frame.evaluate(() => { document.querySelector("main")!.textContent = "typed and not saved"; });
    const typed = () => frame.locator("main").innerText();
    await type();
    await grant({ storage: false });
    await expect(changedNote).toBeVisible();
    await shot(page, "changed-elsewhere");
    // What the person changes themselves without a question leaves it there too.
    await page.locator("[data-goat-app-overflow-trigger]").first().click();
    await page.locator('[data-goat-app-menu-action="permissions"]').click();
    await page.locator("[data-permission-toggle=owner]").waitFor();
    await drawn(page);
    await page.locator("[data-permission-toggle=owner]").click();
    await expect(page.locator("[data-permission-toggle=owner]")).toHaveAttribute("aria-checked", "false");
    expect(await typed()).toBe("typed and not saved");
    expect(await save(frame)).not.toBe("saved");
    // A host that starts again knows none of its pages, so the window would renew them.
    await rig.stopHost();
    await rig.startHost();
    expect([await save(frame) === "saved", await typed()]).toEqual([false, "typed and not saved"]);
    await grant({ storage: true });

    await page.reload();
    frame = await openTab(page, app);
    await type();
    notes.edit("dist/index.html", (text) => text + "<p>Two</p>");
    await rig.rpc("install_local", { path: notes.path, bundleId: (await rig.rpc("preview_local", { path: notes.path })).json.bundleId });
    await expect(changedNote).toBeVisible();
    expect([await save(frame) === "saved", await typed()]).toEqual([false, "typed and not saved"]);
    await changedNote.getByRole("button").click();
    await expect.poll(() => frame.isDetached()).toBe(true);
    frame = await frameOf(page, app);
    expect(await save(frame)).toBe("saved");

    const neighbour: App = { ...app, id: "neighbour" };
    const beside = await openTab(page, neighbour);
    expect(await storedKeys(beside)).toEqual([]);
    await rig.stopHost();
    await rig.startHost();
    expect([await save(beside), await storedKeys(beside)]).toEqual(["saved", ["note"]]);
    expect((await rig.rpc("uninstall", { appId: "neighbour" })).status).toBe(200);
    await expect(page.locator(frameSelector(neighbour))).toHaveCount(0);
    expect(await installedIds(rig)).toEqual(["revoked"]);
  });

  test("a bot of the owner has the same rights as the owner's agent", async ({ rig }) => {
    await install(rig, NOVEL);
    const calls = [{ path: "goat_apps.list" }, { path: "goat_apps.manage", args: { action: "pin_rail", args: { appId: NOVEL.id, slot: "rail", pinned: true }, clientRequestId: "pin" } }, { path: "app.goat_novel.list_books" }];
    const bot = await rig.ws.command({ type: "create_bot", name: "Helper", purpose: "Uses apps.", face: { shape: "circle", color: "goat", goat: true }, modelSelection: AGENT });
    const own = (await rig.agent(calls)).answers;
    const bots = await rig.tell(String(bot.threadId), calls, { expectedPoolOwner: await rig.botHub() });
    for (const answers of [own, bots]) {
      expect(answers.map((answer) => answer.ok), JSON.stringify(answers)).toEqual([true, true, false]);
      expect(answers[0]!.text).toContain("goat-novel");
      // Its page is closed, and both are told so.
      expect(answers[2]!.text).toContain("app_not_open");
    }
    expect((await rig.rpc("get", { appId: NOVEL.id })).json.app.railPinned).toBe(true);
  });
});

test.describe("refusals that say what to do next", () => {
  test("a scheduled task in full access uses apps, and changes none until its owner writes in the thread", async ({ rig }) => {
    await install(rig, NOVEL);
    const calls = [{ path: "goat_apps.discover" }, { path: "app.goat_novel.list_books" }, { path: "goat_apps.list" },
      { path: "goat_apps.manage", args: { action: "uninstall", args: { appId: NOVEL.id }, clientRequestId: "gone" } }];
    const { threadId } = await rig.agent([]);
    const made = await rig.ws.command({ type: "create_scheduled_task", title: "Apps", prompt: prompt(calls), schedule: { type: "interval", everyMs: 3_600_000 }, boundThreadId: threadId });
    const [found, used, ...refused] = await rig.answersOf(threadId, calls.length, () => rig.ws.command({ type: "run_scheduled_task", scheduledTaskId: (made.scheduledTask as { scheduledTaskId: string }).scheduledTaskId }));
    expect(found!.text).toContain("goat_novel");
    expect(used!.text, "it may use the app, and only its page is missing").toContain("app_not_open");
    for (const answer of refused) expect(answer.text, said(answer)).toContain("send a message in this thread");
    expect(await installedIds(rig)).toEqual([NOVEL.id]);
    const [again] = await rig.tell(threadId, [{ path: "goat_apps.list" }]);
    expect(again!.text).toContain(NOVEL.id);
  });

  test("an app that needs a secret, a webhook or a server of its own is refused in window, RPC and tools", async ({ page, rig }) => {
    const { path } = localApp(rig, "needy", (manifest) => {
      manifest.secrets = [{ slot: "signature", label: "Signature", target: "webhook_hmac" }];
      manifest.webhooks = [{ id: "inbox", secretSlot: "signature" }];
    });
    for (const op of ["preview_local", "install_local"]) {
      const { status, json } = await rig.rpc(op, { path });
      expect([status >= 400, json.code], op).toEqual([true, "app_secrets_not_available"]);
    }
    await install(rig, NOVEL);
    const bind = [["bind_secret", { appId: NOVEL.id, slot: "signature", vaultKeyRef: "KEY" }], ["bind_webhook", { appId: NOVEL.id, hookId: "inbox", target: { botId: "main" } }]] as const;
    const { answers } = await rig.agent(bind.map(([action, args]) => ({ path: "goat_apps.manage", args: { action, args, clientRequestId: action } })));
    for (const [n, [op, body]] of bind.entries()) {
      expect((await rig.rpc(op, body)).json.code, op).toBe("app_secrets_not_available");
      expect(said(answers[n])).toContain("does not support either for apps yet");
    }
    // The listener for webhooks from elsewhere opens once the host has recovered.
    for (const base of [rig.base, rig.webhookBase]) {
      const hook = () => fetch(base + "/v1/apps/goat-novel/inbox", { method: "POST", body: "{}" })
        .then(async answer => [answer.status, (await answer.json()).code], () => "closed");
      await expect.poll(hook).toEqual([404, "unknown_webhook"]);
    }
    await goat(page, rig);
    await toHub(page);
    await page.locator("[data-open-github-import-main]").click();
    await page.locator("[data-import-mode=local_dir]").click();
    await page.locator("[data-import-folder]").fill(path);
    await page.locator("[data-preview-import]").click();
    await expect(page.locator("[data-import-error]")).toContainText("does not support either for apps yet");
    await expect(page.locator("[data-confirm-import]")).toBeDisabled();
    await shot(page, "needs-secret");
  });
});

test("GOAT without apps starts, chats, and opens its terminal, panel and settings", async ({ page, rig }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await goat(page, rig);
  await expect(page.locator("[data-sidebar-apps], [data-rail-app]")).toHaveCount(0);
  await page.getByRole("button", { name: "Threads" }).first().click();
  await page.getByRole("textbox", { name: "Message" }).fill("Say something");
  await expect(async () => {
    await page.getByRole("button", { name: "Send", exact: true }).click();
    await expect(page.getByText("Models are still loading.")).toHaveCount(0, { timeout: 1000 });
  }).toPass();
  await expect(page.getByText("Nothing to call.")).toBeVisible();
  await page.getByRole("button", { name: "Toggle terminal drawer" }).click();
  await expect(page.getByRole("textbox", { name: "Terminal input" })).toBeVisible();
  await page.getByRole("button", { name: /right panel/i }).first().click();
  await shot(page, "no-apps");
  await hub(page);
  await expect(page.locator("[data-catalog-app]")).toHaveCount(2);
  await page.locator("[data-rail-dest=terminals] [role=button]").click();
  await page.getByRole("button", { name: "Account and settings" }).click();
  await page.getByRole("menuitem", { name: /settings/i }).first().click();
  await expect(page.getByText("Appearance").first()).toBeVisible();
  expect(errors).toEqual([]);
});

test("the desktop app installs, draws and keeps both apps, also over a restart of its host @desktop", async ({}, info) => {
  const rig = new AppsRig("desktop");
  const page = await rig.startDesktop();
  try {
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await goat(page, rig);
    await hub(page);
    for (const { id } of [CANVAS, NOVEL]) await page.locator('[data-catalog-install="' + id + '"]').click();
    const canvas = await openTab(page, CANVAS);
    await canvasSaved(canvas);
    await retype(canvas, /^Choose Team$/, "On the desktop");
    await canvasSaved(canvas);
    await shot(page, "desktop-canvas");
    let novel = await openTab(page, NOVEL);
    await startWriting(novel);
    await writer(novel).fill("데스크톱에서 쓴 원고");
    await novelSaved(novel);
    await shot(page, "desktop-novel");
    // Typed at the moment the host dies: the desktop gives the new host a new token and draws the window again.
    rig.killDesktopHost();
    await writer(novel).fill("저장되기 전에 쓴 문장");
    // Without a sign-in it is drawn once more when the new host has said so, 2 s later while Pen starts, and that closes the apps again.
    await (await page.waitForResponse((answer) => answer.url().endsWith("/api/account/status") && answer.ok())).finished();
    await expect.poll(() => novel.isDetached()).toBe(true);
    await drawn(page);
    // Its tab is back where the person was, and says what was lost.
    const lost = page.locator('[data-goat-app-surface="goat-novel"] [data-goat-app-ended="yes"]');
    await expect(lost).toContainText("was not stored yet");
    await ready(await frameOf(page, NOVEL), NOVEL);
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      await shot(page, "desktop-lost-text-" + colorScheme);
    }
    await lost.getByRole("button").click();
    await expect(lost).toHaveCount(0);
    novel = await openTab(page, NOVEL);
    await startWriting(novel);
    info.annotations.push({ type: "text typed while the host died", description: await writer(novel).inputValue() });
    await expect(writer(novel)).toHaveValue(/데스크톱에서 쓴 원고|저장되기 전에 쓴 문장/);
    const again = await openTab(page, CANVAS);
    await expect(again.locator("[data-layer-id]", { hasText: /^On the desktop$/ })).toBeVisible();
    await page.locator("[data-goat-app-overflow-trigger]").first().click();
    await page.locator('[data-goat-app-menu-action="open-in-dock"]').click();
    await ready(await frameOf(page, CANVAS), CANVAS);
    await shot(page, "desktop-dock");
    expect(errors).toEqual([]);
  } finally {
    await rig.stop();
  }
});
