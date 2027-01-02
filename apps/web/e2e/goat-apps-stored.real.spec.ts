// discipline-allow: test-no-duplicate-sibling-file What happens between the answer to an agent and the store. The suite of threads is at its size.
// discipline-allow: test-bloat-ratio It proves host, window, agent and the page of an app together, also while the window of the desktop app closes. No unit suite can.
// An edit that an agent was told is done has to be there again, whatever ends the page right after the answer. GOAT Canvas at
// its pinned commit, in the window of the desktop app (GOAT2_E2E_WINDOW=electron). On Linux it needs an X server (DISPLAY).
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { expect, type Frame, type Page } from "@playwright/test";
import type { AgentAnswer, AppsRig } from "./support/goatAppsHost.ts";
import { CANVAS, frameOf, goat, inViews, install, localApp, NOVEL, openTab, person, ready, said, shot, show, stored, storedKeys, test } from "./support/goatApps.ts";

const FIRST = "First thread", SECOND = "Second thread";
const open = { path: "goat_apps.manage", args: { action: "open", args: { appId: CANVAS.id }, clientRequestId: "open-canvas" } };
const find = (query: string) => ({ path: "app.goat_canvas.find_layers", args: { query } });
const rename = (nodeId: string, text: string) => ({ path: "app.goat_canvas.patch_layers", args: { ops: [{ op: "update_text", nodeId, text }] } });
const isOk = (answer: AgentAnswer | undefined) => { expect(answer?.ok, said(answer)).toBe(true); };
const inStore = async (frame: Frame, text: string) => {
  const values = await Promise.all((await storedKeys(frame)).map(async (key) => (await stored(frame, key))?.value ?? ""));
  return values.some((value) => value.includes(text));
};
const canvasOnScreen = async (page: Page) => ready(await frameOf(page, CANVAS), CANVAS);

/** Two threads with the same design. The agent of the second one changes it, in a page that is on screen or not. */
async function twoThreads(page: Page, rig: AppsRig, where: string, canvas = CANVAS) {
  await install(rig, canvas);
  const [first, second] = [await rig.agent([], { title: FIRST }), await rig.agent([], { title: SECOND })].map(({ threadId }) => threadId);
  await goat(page, rig);
  await page.getByRole("button", { name: "Threads" }).first().click();
  await rig.tell(first!, [open]);
  await rig.tell(second!, [open]);
  let layer: string | undefined;
  // Canvas answers before it has read its design, and finds nothing then.
  await expect(async () => {
    const [found] = await rig.tell(second!, [find("Connect a repository")]);
    layer = /\\*"id\\*":\\*"([^"\\]+)/.exec(found?.text ?? "")?.[1];
    expect(layer, said(found)).toBeTruthy();
  }).toPass();
  const shown = where === "on screen" ? SECOND : FIRST;
  await show(page, shown);
  return { first: first!, second: second!, layer: layer!, shown };
}

for (const where of ["on screen", "out of sight"]) {
  test("an edit of an agent reaches the store soon after the answer, in a page " + where, async ({ page, rig }) => {
    const { second, layer } = await twoThreads(page, rig, where);
    const frame = await canvasOnScreen(page), times: number[] = [];
    for (let n = 0; n < 8; n++) {
      const [answer] = await rig.tell(second, [rename(layer, "Edit " + n)]);
      const answered = Date.now();
      isOk(answer);
      await expect.poll(() => inStore(frame, "Edit " + n), { intervals: [25] }).toBe(true);
      times.push(Date.now() - answered);
    }
    console.log("STORED " + where + ", ms after the answer: " + times.join(" "));
  });

  for (const wait of [0, 5_000]) {
    test("an edit that was answered with ok is kept when the window loads again " + wait + " ms later, in a page " + where, async ({ page, rig }) => {
      // A window that loads again takes its pages with it, whatever GOAT does.
      test.fixme(wait === 0, "needs a GOAT Canvas that answers only once its change is stored");
      const { first, second, layer, shown } = await twoThreads(page, rig, where);
      const kept: boolean[] = [];
      for (let n = 0; n < 3; n++) {
        await canvasOnScreen(page);
        const [answer] = await rig.tell(second, [rename(layer, "Kept " + n)]);
        isOk(answer);
        await page.waitForTimeout(wait);
        await page.reload();
        const start = page.getByRole("button", { name: /Continue without signing in|로그인 없이/ });
        await start.or(page.locator("[data-rail-apps]")).first().waitFor();
        if (await start.isVisible()) await start.click();
        await page.getByRole("button", { name: "Threads" }).first().click();
        // Both agents ask for their page, which opens them again.
        for (const thread of [first, second]) await rig.tell(thread, [open, find("Choose Team")]);
        await show(page, shown);
        const frame = await canvasOnScreen(page);
        // Long enough for whatever still writes, as an edit takes up to two seconds to get there.
        for (let tries = 0; tries < 20 && !await inStore(frame, "Kept " + n); tries++) await page.waitForTimeout(200);
        kept.push(await inStore(frame, "Kept " + n));
      }
      console.log("KEPT " + where + ", window loaded again after " + wait + " ms: " + kept.join(" "));
      expect(kept).toEqual([true, true, true]);
    });
  }
}

/** What the apps have stored, by key, read from the files of the host. */
function storedBy(rig: AppsRig): [string, string][] {
  const dir = join(rig.dataDir, "apps/kv");
  if (!existsSync(dir)) return [];
  return readdirSync(dir).filter((name) => name.endsWith(".sqlite")).flatMap((name) => {
    const db = new DatabaseSync(join(dir, name), { readOnly: true, timeout: 2_000 });
    try {
      // The file is there a moment before its table.
      if (!db.prepare("SELECT 1 FROM sqlite_master WHERE name = 'kv'").get()) return [];
      return db.prepare("SELECT key, value FROM kv").all().map(({ key, value }): [string, string] => [String(key), String(value)]);
    } finally {
      db.close();
    }
  });
}
/** A conflict copy is not the design. Two pages that open an empty storage at once can leave one of the example. */
const designsOf = (rig: AppsRig) => storedBy(rig).filter(([key]) => !key.startsWith("conflict/"));
const isInDesign = (rig: AppsRig, text: string) => designsOf(rig).some(([, value]) => value.includes(text));
async function becomesStored(page: Page, rig: AppsRig, text: string): Promise<boolean> {
  for (let tries = 0; tries < 24 && !isInDesign(rig, text); tries++) await page.waitForTimeout(250);
  if (!isInDesign(rig, text)) console.log("NOT IN THE DESIGN: " + text + " " + (storedBy(rig).filter(([, value]) => value.includes(text)).map(([key]) => key).join() || "nowhere"));
  return isInDesign(rig, text);
}
/** Two pages that open on an empty storage at once both store the example, and the edit of one becomes a conflict copy. */
async function storedDesign(page: Page, rig: AppsRig, thread: string, layer: string) {
  for (let n = 0; n < 3; n++) {
    isOk((await rig.tell(thread, [rename(layer, "Stored before " + n)]))[0]);
    if (await becomesStored(page, rig, "Stored before " + n)) return;
  }
  throw new Error("the design is not stored");
}

let requests = 0;
/** The host answers a request that it knows from memory, so each one needs a name of its own. */
const close = () => ({ path: "goat_apps.manage", args: { action: "close", args: { appId: CANVAS.id }, clientRequestId: "close-canvas-" + ++requests } });
const ENDS = {
  "its agent closes the app": async (_page: Page, rig: AppsRig, thread: string, edit: { path: string }) => rig.tell(thread, [edit, close()]),
  "the person closes the app": async (page: Page, rig: AppsRig, thread: string, edit: { path: string }) => {
    const answers = await rig.tell(thread, [edit]);
    // Hidden from screen readers, which close a tab with a key.
    await page.locator("[data-right-panel-tab]", { hasText: CANVAS.name }).locator('button[aria-label^="Close"]').click();
    return answers;
  },
  "the person presses in the app and leaves the thread": async (page: Page, rig: AppsRig, thread: string, edit: { path: string }) => {
    await (await canvasOnScreen(page)).locator("[data-layer-id]").first().click({ force: true });
    const answers = await rig.tell(thread, [edit]);
    await show(page, FIRST);
    return answers;
  },
};
for (const [how, end] of Object.entries(ENDS)) {
  test("an edit that was answered with ok is kept when " + how + " right after it", async ({ page, rig }) => {
    const { second, layer } = await twoThreads(page, rig, "on screen");
    await storedDesign(page, rig, second, layer);
    const kept: boolean[] = [];
    for (let n = 0; n < 3; n++) {
      await canvasOnScreen(page);
      for (const answer of await end(page, rig, second, rename(layer, "Ended " + n + "."))) isOk(answer);
      kept.push(await becomesStored(page, rig, "Ended " + n + "."));
      // The page goes once it is done, and never stays behind.
      if (!how.includes("leaves")) await expect(page.locator('[data-goat-app-thread="' + second + '"]')).toHaveCount(0);
      await show(page, SECOND);
      await rig.tell(second, [{ ...open, args: { ...open.args, clientRequestId: "open-again-" + n } }]);
    }
    console.log("KEPT when " + how + ": " + kept.join(" "));
    expect(kept).toEqual([true, true, true]);
  });
}

test("a page that still stores after it was closed is the one that the next call gets", async ({ page, rig }) => {
  const { second, layer } = await twoThreads(page, rig, "on screen");
  await storedDesign(page, rig, second, layer);
  const pages = page.locator('[data-goat-app-thread="' + second + '"]');
  const load = await pages.getAttribute("data-goat-app-load");
  for (const answer of await ENDS["the person closes the app"](page, rig, second, rename(layer, "Closed and called."))) isOk(answer);
  await expect(pages).toHaveAttribute("inert");
  const [found] = await rig.tell(second, [find("Closed and called.")]);
  isOk(found);
  expect(found?.text).toContain("Closed and called.");
  // Longer than any page that ends goes on.
  await page.waitForTimeout(5_000);
  await expect(pages).toHaveCount(1);
  await expect(pages).toHaveAttribute("data-goat-app-load", load!);
  expect(isInDesign(rig, "Closed and called.")).toBe(true);
});

for (const colorScheme of ["light", "dark"] as const) {
  test("a change that the host refused is told to the agent and in the thread, and GOAT says when it waits for its apps, " + colorScheme, async ({ page, rig }) => {
    const { path, edit } = localApp(rig, "too-large");
    edit("dist/index.html", (text) => text.replace("args => (", "args => (goat.storage.set('note', 'x'.repeat(args.text.length * 1_000_000)).catch(() => {}), "));
    await rig.rpc("install_local", { path, bundleId: (await rig.rpc("preview_local", { path })).json.bundleId });
    await page.emulateMedia({ colorScheme });
    const { threadId } = await rig.agent([], { title: FIRST });
    await goat(page, rig);
    await page.getByRole("button", { name: "Threads" }).first().click();
    await show(page, FIRST);
    const manage = (action: string) => ({ path: "goat_apps.manage", args: { action, args: { appId: "too-large" }, clientRequestId: action + "-too-large" } });
    const store = (text: string) => ({ path: "app.too_large.echo", args: { text } });
    const [, stored] = await rig.tell(threadId, [manage("open"), store("1")]);
    isOk(stored);
    // As the desktop app does before an update, which then does not come.
    await page.evaluate(() => { window.dispatchEvent(new CustomEvent("goat2:before-close", { detail: { waits: [] } })); });
    await expect(page.getByText("GOAT is saving your apps")).toBeVisible();
    await shot(page, "apps-saving-" + colorScheme);
    await expect(page.getByText("GOAT is saving your apps")).toHaveCount(0);
    await page.evaluate(() => { window.dispatchEvent(new Event("goat2:shown-again")); });
    const [, closed] = await rig.tell(threadId, [store("1234567890"), manage("close")]);
    expect(closed?.ok, said(closed)).toBe(false);
    expect(closed?.text).toContain("app_change_not_stored");
    await expect(page.getByText("Its last change was not stored.")).toBeVisible();
    await shot(page, "apps-not-stored-" + colorScheme);
    // The app does not start again by itself, so that it can be closed.
    const tab = page.locator("[data-right-panel-tab]", { hasText: "too-large" });
    await tab.locator('button[aria-label^="Close"]').click();
    await page.waitForTimeout(4_500);
    await expect(tab).toHaveCount(0);
  });
}

/** What the desktop app has of its windows. */
const windowsOf = (rig: AppsRig) => rig.desktop!.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows().map((one) => ({ id: one.webContents.id, isVisible: one.isVisible() })));
// The red button, the menu and this send a window the same action. Command-W closes only tabs.
const closeWindow = (rig: AppsRig) => rig.desktop!.evaluate(({ BrowserWindow }) => { BrowserWindow.getAllWindows()[0]!.close(); });
const isOnScreen = async (rig: AppsRig) => (await windowsOf(rig)).some((one) => one.isVisible);
const clickDock = (rig: AppsRig) => rig.desktop!.evaluate(({ app }) => { app.emit("activate"); });
const isGone = (rig: AppsRig) => expect.poll(async () => (await windowsOf(rig)).length).toBe(0);
const GOES = {
  // Elsewhere the last window takes GOAT with it.
  ...(process.platform === "darwin" && { "the window is closed": async (rig: AppsRig) => { await closeWindow(rig); expect(await isOnScreen(rig)).toBe(false); await isGone(rig); } }),
  "the last window is closed, which quits GOAT on Linux": async (rig: AppsRig) => {
    const quits = new Promise<void>((done) => { rig.desktop!.once("close", () => done()); });
    await rig.desktop!.evaluate(({ app }) => { app.on("window-all-closed", () => { app.quit(); }); });
    await closeWindow(rig);
    await quits;
  },
  "GOAT quits": (rig: AppsRig) => rig.quitDesktop(),
  // The app takes no more commands once it quits, so it clicks by itself, and says when its window is out of sight again.
  "GOAT quits and somebody clicks it in the Dock meanwhile": async (rig: AppsRig) => {
    const isAway = join(rig.dir, "is-away");
    await rig.desktop!.evaluate(({ app, BrowserWindow }, path) => {
      let cameBack: boolean | undefined;
      const watch = setInterval(() => {
        const [win] = BrowserWindow.getAllWindows();
        if (!win || win.isVisible()) return;
        if (cameBack === undefined) { app.emit("activate"); cameBack = win.isVisible(); return; }
        clearInterval(watch);
        process.getBuiltinModule("fs").writeFileSync(path, String(cameBack));
      }, 20);
    }, isAway);
    await rig.quitDesktop();
    // What the person writes in a window that stays is lost.
    expect(existsSync(isAway) && readFileSync(isAway, "utf8")).toBe("true");
  },
};
/** Fields of an app that the person is in, and what they write goes in. Answers the page that has the field: an app in a view has its own. */
const FIELDS = {
  "GOAT Canvas": async (page: Page, rig: AppsRig) => {
    const { second, layer } = await twoThreads(page, rig, "on screen");
    await storedDesign(page, rig, second, layer);
    const canvas = await canvasOnScreen(page);
    await canvas.locator("[data-layer-id]", { hasText: "Stored before" }).last().dblclick({ force: true });
    await canvas.page().keyboard.press("ControlOrMeta+a");
    return canvas.page();
  },
  "GOAT Novel": async (page: Page, rig: AppsRig) => {
    await install(rig, NOVEL);
    await goat(page, rig);
    const novel = await openTab(page, NOVEL);
    await novel.getByRole("button", { name: "쓰기", exact: true }).click();
    await novel.getByLabel("원고 본문").click();
    return novel.page();
  },
};
const inElectron = process.env.GOAT2_E2E_WINDOW === "electron";
for (const [how, goes] of inElectron ? Object.entries(GOES) : []) {
  // Out of sight a page takes longest to store, and the host ends about a second after a quit.
  test("an edit that was answered with ok is kept when " + how + " right after it", async ({ page, rig }) => {
    const { second, layer } = await twoThreads(page, rig, "out of sight");
    await storedDesign(page, rig, second, layer);
    isOk((await rig.tell(second, [rename(layer, "Right before.")]))[0]);
    await goes(rig);
    expect(isInDesign(rig, "Right before.")).toBe(true);
  });

  for (const [what, opens] of Object.entries(FIELDS)) {
    test("words in a text field of " + what + " that is still open are kept when " + how, async ({ page, rig }, info) => {
      const written = await opens(page, rig);
      await written.keyboard.insertText("아직 쓰는 중인 ");
      // The last syllable is not finished either.
      const keys = await written.context().newCDPSession(written);
      for (const text of ["ㅁ", "무", "문"]) await keys.send("Input.imeSetComposition", { text, selectionStart: 1, selectionEnd: 1 });
      await page.waitForTimeout(info.repeatEachIndex % 2 ? 1_500 : 0);
      await goes(rig);
      expect(isInDesign(rig, "아직 쓰는 중인 문")).toBe(true);
    });
  }
}

if (inElectron) test("an agent goes on in an app while the window of GOAT is hidden", async ({ page, rig }) => {
  const { second, layer } = await twoThreads(page, rig, "on screen");
  await storedDesign(page, rig, second, layer);
  await rig.desktop!.evaluate(({ BrowserWindow }) => { BrowserWindow.getAllWindows()[0]!.hide(); });
  isOk((await rig.tell(second, [rename(layer, "Nobody looks.")]))[0]);
  expect(await becomesStored(page, rig, "Nobody looks.")).toBe(true);
  // Playwright keeps a page running that is frozen for a person. Main slows such a page down too, which can be seen.
  const isSlow = await rig.desktop!.evaluate(({ webContents }) => webContents.getAllWebContents().filter((each) => each.getURL().includes("/app-page?")).map((each) => each.getBackgroundThrottling()));
  expect(isSlow).toEqual(inViews ? [false, false] : []);
});

if (inElectron && process.platform === "darwin") {
  for (const [how, opens] of Object.entries({
    "in the Dock": clickDock,
    "by a link": (rig: AppsRig, threadId: string) => rig.desktop!.evaluate(({ app }, url) => { app.emit("open-url", { preventDefault() {} }, url); }, "goat-thread://v1/" + threadId),
  })) test("a window that is opened again " + how + " right after it was closed is the same one, with one page of the app", async ({ page, rig }) => {
    const { second, layer } = await twoThreads(page, rig, "on screen");
    await storedDesign(page, rig, second, layer);
    const [before] = await windowsOf(rig);
    isOk((await rig.tell(second, [rename(layer, "Opened again.")]))[0]);
    await closeWindow(rig);
    expect(await isOnScreen(rig)).toBe(false);
    await opens(rig, second);
    await page.waitForTimeout(6_000);
    expect(await windowsOf(rig)).toEqual([{ id: before!.id, isVisible: true }]);
    await expect(page.locator('[data-goat-app-thread="' + second + '"]')).toHaveCount(1);
    isOk((await rig.tell(second, [rename(layer, "And it goes on.")]))[0]);
    expect(await becomesStored(page, rig, "And it goes on.")).toBe(true);
  });

  test("an app hears once that its window goes, once that it is back and nothing when the person only goes elsewhere", async ({ page, rig }) => {
    const { path, edit } = localApp(rig, "watcher"), WATCHER = { ...CANVAS, id: "watcher", name: "Notes watcher" };
    edit("dist/index.html", (html) => html + "<button>Press</button><script>window.seen = []; document.addEventListener('visibilitychange', () => seen.push(document.visibilityState + ' ' + document.hidden));</script>");
    await rig.rpc("install_local", { path, bundleId: (await rig.rpc("preview_local", { path })).json.bundleId });
    const [first] = [await rig.agent([], { title: FIRST }), await rig.agent([], { title: SECOND })];
    await goat(page, rig);
    await page.getByRole("button", { name: "Threads" }).first().click();
    await rig.tell(first!.threadId, [{ ...open, args: { ...open.args, args: { appId: WATCHER.id } } }]);
    await show(page, FIRST);
    const watcher = await frameOf(page, WATCHER);
    const seen = () => watcher.evaluate(() => (window as unknown as { seen: string[] }).seen);
    await watcher.getByRole("button", { name: "Press" }).click();
    await show(page, SECOND);
    await show(page, FIRST);
    expect(await seen()).toEqual([]);
    await closeWindow(rig);
    await expect.poll(seen).toEqual(["hidden true"]);
    await clickDock(rig);
    await expect.poll(seen).toEqual(["hidden true", "visible false"]);
  });

  test("an agent that works on while the window is closed hears ok only for what is stored", async ({ page, rig }) => {
    const { second, layer } = await twoThreads(page, rig, "out of sight");
    await storedDesign(page, rig, second, layer);
    let last = "";
    let isOver = false;
    const works = (async () => {
      for (let n = 0; n < 200 && !isOver; n++) {
        const [answer] = await rig.tell(second, [rename(layer, "Step " + n + ".")]);
        if (!answer?.ok) return;
        last = "Step " + n + ".";
      }
    })();
    await page.waitForTimeout(1_500);
    await closeWindow(rig);
    await isGone(rig);
    isOver = true;
    await works;
    expect(last).toContain("Step");
    expect(isInDesign(rig, last)).toBe(true);
  });
}

/** The one that GOAT installed before. It does not store an open text field by itself. */
const FORMER = { ...CANVAS, commitSha: "9559ecbf28202a21d410ec4f3f15d07d703df015" };
const offer = (page: Page) => page.locator('[data-catalog-update="goat-canvas"]');
const question = (page: Page) => page.getByRole("alertdialog").or(page.getByRole("dialog"));
const answers = (page: Page, name: RegExp) => question(page).getByRole("button", { name }).click();
const isVersion = (page: Page, { commitSha }: { commitSha: string }) => expect(page.locator('[data-installed-app="goat-canvas"]')).toContainText(commitSha.slice(0, 10));
const toThread = async (page: Page, title: string) => { await page.getByRole("button", { name: "Threads" }).first().click(); await show(page, title); };
for (const colorScheme of ["light", "dark"] as const) {
  test("an earlier GOAT Canvas is offered the update, which takes nothing that is not stored without a word, " + colorScheme, async ({ page, rig }) => {
    await page.emulateMedia({ colorScheme });
    const { first, second, layer } = await twoThreads(page, rig, "on screen", FORMER);
    await storedDesign(page, rig, second, layer);
    const former = await canvasOnScreen(page);
    await former.locator("[data-layer-id]", { hasText: "Stored before" }).last().dblclick({ force: true });
    await former.page().keyboard.press("ControlOrMeta+a");
    await former.page().keyboard.type("Words in an open field");
    await page.locator("[data-rail-apps]").click();
    await shot(page, "app-update-" + colorScheme);
    await offer(page).click();
    await expect(question(page)).toContainText("text that is not saved yet");
    await expect(question(page)).toHaveCSS("opacity", "1");
    await shot(page, "app-update-unsaved-" + colorScheme);
    await answers(page, /cancel/i);
    await isVersion(page, FORMER);
    await toThread(page, SECOND);
    const canvas = await canvasOnScreen(page);
    await canvas.getByText("Words in an open field").first().click();
    await canvas.page().keyboard.press("Enter");
    expect(await becomesStored(page, rig, "Words in an open field")).toBe(true);
    // The agent of the other thread changes something at the moment of the click.
    await page.locator("[data-rail-apps]").click();
    isOk((await rig.tell(first, [rename(layer, "Right before.")]))[0]);
    await offer(page).click();
    await answers(page, /^(ok|continue|confirm)/i);
    // It goes on meanwhile, and its call waits for the new version.
    isOk((await rig.tell(first, [find("Right before.")]))[0]);
    await isVersion(page, CANVAS);
    expect(isInDesign(rig, "Right before.")).toBe(true);
  });
}

test("an update that fails leaves the page as it is, and one that works leaves every design as it was", async ({ page, rig }) => {
  const { first, second, layer } = await twoThreads(page, rig, "on screen", FORMER);
  await storedDesign(page, rig, second, layer);
  const before = new Map(designsOf(rig));
  const canvas = await canvasOnScreen(page), text = canvas.locator("[data-layer-id]", { hasText: "Stored before" }).last();
  // Nothing is left of this once the page loads again.
  await canvas.evaluate(() => { document.body.dataset.heard = ""; for (const type of ["pointerdown", "keydown"]) addEventListener(type, () => { document.body.dataset.heard += type; }, true); });
  const heard = () => canvas.evaluate(() => document.body.dataset.heard);
  const arrives = Promise.withResolvers<void>();
  await page.route("**/api/apps/rpc/update_sha", async (route) => {
    await arrives.promise;
    await route.continue({ postData: JSON.stringify({ ...route.request().postDataJSON(), commitSha: "0123456789abcdef0123456789abcdef01234567" }) });
  }, { times: 1 });
  await page.locator("[data-rail-apps]").click();
  await offer(page).click();
  await answers(page, /^(ok|continue|confirm)/i);
  // While the new version is on its way nobody can type into the page, where it would be lost, and the call of an agent waits. The host hears that again for a session that is renewed meanwhile.
  await toThread(page, SECOND);
  await expect(page.locator("[data-goat-app-page]:not([inert])").getByRole("status")).toHaveText("Updating...");
  await expect(page.locator("[data-goat-app-page]:not([inert]) > .goat-app-page-body")).toHaveAttribute("inert", "");
  await shot(page, "app-updating");
  const presses = await person(page).aim(text);
  await presses();
  await presses();
  await person(page).type("Typed too late");
  await Promise.all([page.waitForRequest((sent) => sent.url().endsWith("/rpc/finish") && sent.postDataJSON().finishing === true), rig.rpc("update_sha", { appId: CANVAS.id, commitSha: FORMER.commitSha })]);
  const call = rig.tell(first, [find("Stored before")]);
  await page.locator("[data-rail-apps]").click();
  await expect(offer(page)).toBeDisabled();
  arrives.resolve();
  await expect(page.getByRole("alert").first()).toBeVisible();
  await isVersion(page, FORMER);
  isOk((await call)[0]);
  await toThread(page, SECOND);
  await canvasOnScreen(page);
  expect(await heard()).toBe("");
  await text.click({ force: true });
  await expect.poll(heard).toBe("pointerdown");
  await page.locator("[data-rail-apps]").click();
  await offer(page).click();
  await answers(page, /^(ok|continue|confirm)/i);
  await isVersion(page, CANVAS);
  for (const thread of [first, second]) isOk((await rig.tell(thread, [find("Stored before")]))[0]);
  expect(new Map(designsOf(rig))).toEqual(before);
});
