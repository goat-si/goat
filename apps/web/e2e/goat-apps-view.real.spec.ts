// discipline-allow: test-no-duplicate-sibling-file goat-apps.real.spec.ts runs in Chromium, and what this covers exists only in Electron
// discipline-allow: test-bloat-ratio It drives apps/desktop/src/appPages, crates/goat2-host and apps/web together.
// Agents in the page of an app beside a person who types, in the real window of the desktop app. The person's keys come from
// the system (support/realInput.ts), because Playwright gives a page no real focus. Needs GOAT2_E2E_DESKTOP=1.
import { randomUUID } from "node:crypto";
import { mkdirSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type ElectronApplication, type Frame, type Page } from "@playwright/test";
import { AppsRig } from "./support/goatAppsHost.ts";
import { CANVAS, canvasSaved, hub, stored } from "./support/goatApps.ts";
import { clickAt, pressKey, stopInput, typeText } from "./support/realInput.ts";


/** The pages of the app, without GOAT's own document around each. */
async function pagesOf(app: ElectronApplication, count: number): Promise<Frame[]> {
  let found: Frame[] = [];
  await expect.poll(async () => {
    found = app.context().pages().filter((page) => page.url().includes("/app-page?")).flatMap((page) => page.frames()).filter((frame) => frame.parentFrame() !== null);
    found = (await Promise.all(found.map(async (frame) => ((await frame.locator('[data-layer-id="demo-hero"]').count().catch(() => 0)) > 0 ? [frame] : [])))).flat();
    return found.length;
  }).toBe(count);
  return found;
}
/** Which contents have the keyboard, and which views are drawn. */
const keyboardAt = (app: ElectronApplication) => app.evaluate(({ webContents }) => webContents.getAllWebContents().find((contents) => contents.isFocused())?.getURL() ?? "");
const drawn = (app: ElectronApplication) => app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows().flatMap((win) => win.contentView.children).filter((view) => view.getVisible()).map((view) => view.getBounds()));
const layer = (frame: Frame, text: RegExp) => frame.locator("[data-layer-id]", { hasText: text });
/** The middle of a layer, as an agent names it. */
async function middle(frame: Frame, text: RegExp) {
  const box = (await layer(frame, text).last().boundingBox())!;
  return JSON.stringify({ x: Math.round(box.x + box.width / 2), y: Math.round(box.y + box.height / 2) });
}
/** Playwright lets every page say that it has the focus. GOAT asks its window whether the person is there or in the app. */
const withoutPretence = async (page: Page) => { await (await page.context().newCDPSession(page)).send("Emulation.setFocusEmulationEnabled", { enabled: false }); };
/** Canvas fits its view some time after it opened, which moves everything. */
const still = (frame: Frame, text: RegExp) => expect(async () => {
  const before = await middle(frame, text);
  await frame.page().waitForTimeout(1_500);
  expect(await middle(frame, text)).toBe(before);
}).toPass();
test.afterEach(stopInput);
const pressAt = async (app: ElectronApplication, x: number, y: number) => {
  const at = await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows().find((win) => win.isVisible() && win.webContents.getURL() !== "")!.getContentBounds());
  await clickAt(at.x + x, at.y + y);
};

test("agents work in the page of an app while the person types, and the person goes first @desktop", async ({}) => {
  const rig = new AppsRig("view");
  const page = await rig.startDesktop({ GOAT2_APP_PAGE_VIEWS: "1", ...(process.env.DISPLAY && { DISPLAY: process.env.DISPLAY }) });
  const app = rig.desktop!;
  await withoutPretence(page);
  try {
    await page.getByRole("button", { name: /Continue without signing in|로그인 없이/ }).click();
    await hub(page);
    await page.locator('[data-catalog-install="' + CANVAS.id + '"]').click();
    await page.locator('[data-sidebar-app="' + CANVAS.id + '"]').click();
    const [mine] = await pagesOf(app, 1);
    await canvasSaved(mine!);

    const agentWithPage = async (title: string) => (await rig.agent([{ path: "goat_apps.open", args: { appId: CANVAS.id, clientRequestId: randomUUID() } }], { title, runtimeMode: "full-access" })).threadId;
    const a = await agentWithPage("Agent A"), b = await agentWithPage("Agent B");
    const [, ofA, ofB] = await pagesOf(app, 3);
    const cellCall = (code: string) => ({ path: "screen.run", args: { code: 'const t = await screen.openTab({ app: "' + CANVAS.id + '" });\n' + code } });
    const cell = async (thread: string, code: string) => (await rig.tell(thread, [cellCall(code)]))[0]!.text;
    /** As an agent that looks before it types: the editor opens a moment after the press, and a busy app takes longer. */
    const retype = async (thread: string, frame: Frame, from: RegExp, to: string) => {
      expect(await cell(thread, "await t.observe(); await t.click(" + await middle(frame, from) + ", { count: 2 });")).toMatch(/status\W+completed/);
      await expect(frame.locator("[data-layer-id][contenteditable]", { hasText: from })).toBeFocused();
      return cell(thread, 'await t.press("Ctrl+a"); await t.type("' + to + '"); await t.press("Enter");');
    };

    /** A batch of an agent, once its first steps are in the page. A cell makes at most 64 calls. */
    const atWork = async (thread: string, frame: Frame, event: "keydown" | "mousedown" = "keydown") => {
      await frame.evaluate((name) => {
        const heard = window as unknown as { steps: number };
        heard.steps = 0;
        window.addEventListener(name, () => { heard.steps += 1; }, true);
      }, event);
      const step = event === "keydown" ? 't.press("Shift")' : "t.click({ x: 8, y: 320 })";
      const answer = cell(thread, "await t.observe(); for (let n = 0; n < 55; n += 1) await " + step + '; return "went on";');
      await expect.poll(() => frame.evaluate(() => (window as unknown as { steps: number }).steps), { intervals: [50] }).toBeGreaterThan(2);
      return { answer };
    };

    // An app hears that nobody sees it only when its page is about to end, and not when it is covered or out of sight.
    await ofA!.evaluate(() => {
      const heard: string[] = [];
      Object.assign(window, { heard });
      document.addEventListener("visibilitychange", () => heard.push(document.visibilityState));
    });
    const sight = () => ofA!.evaluate(() => [document.visibilityState, ...(window as unknown as { heard: string[] }).heard]);
    expect(await sight(), "out of sight").toEqual(["visible"]);

    // The thread of agent A, with its app on screen beside the message box.
    await page.locator("[data-rail-threads], button").filter({ hasText: /^(Threads|스레드)$/ }).or(page.getByRole("button", { name: /^(Threads|스레드)$/ })).first().click();
    await page.getByText("Agent A", { exact: true }).first().click();
    await expect.poll(async () => (await drawn(app)).length).toBe(1);
    const message = page.locator('[contenteditable="true"][role="textbox"], [contenteditable="true"][aria-label]').last();
    const box = (await message.boundingBox())!;
    await pressAt(app, box.x + 40, box.y + box.height / 2);
    await expect.poll(() => keyboardAt(app)).toBe(page.url());

    await Promise.all([still(ofA!, /^Choose Team$/), still(ofB!, /^Connect a repository$/)]);
    const words = Array.from({ length: 90 }, (_, n) => "w" + n + "qz").join(" ");
    let typing = true;
    const person = typeText(words, 28).finally(() => { typing = false; });
    const keyboard = new Set<string>();
    const watch = (async () => { while (typing) keyboard.add(await keyboardAt(app)); })();
    let left = /^Choose Team$/, right = /^Connect a repository$/, edits = 0;
    while (typing) {
      const [first, second] = ["팀으로 시작 " + edits, "저장소 연결 " + edits];
      const answers = await Promise.all([retype(a, ofA!, left, first), retype(b, ofB!, right, second)]);
      for (const answer of answers) expect(answer, "edit " + edits).toMatch(/status\W+completed/);
      for (const frame of [ofA!, ofB!]) for (const text of [first, second]) await expect(layer(frame, new RegExp("^" + text + "$")).last()).toBeAttached();
      [left, right] = [new RegExp("^" + first + "$"), new RegExp("^" + second + "$")];
      edits += 1;
    }
    await Promise.all([person, watch]);
    await expect(message).toHaveText(words);
    expect([...keyboard], "the keyboard stayed with the message box").toEqual([page.url()]);
    expect(edits).toBeGreaterThan(1);
    for (const text of [left, right]) await expect(layer(mine!, text).last(), "and the third page has both").toBeAttached();

    // While one agent is in the middle of a long batch, the other one does all of its work in the page of its own thread.
    const long = await atWork(a, ofA!);
    let isWorking = true;
    const ended = long.answer.then((answer) => { isWorking = false; return answer; });
    const beside = await cell(b, "await t.observe(); await t.click({ x: 8, y: 320 });");
    expect(beside).toMatch(/status\W+completed/);
    expect(beside).toMatch(/laneMs\W+0\b/);
    expect(isWorking, "the first agent is still at work").toBe(true);
    expect(await ended).toContain("went on");

    // An agent's Tab over the edge of the app leaves the keyboard where it is.
    expect(await cell(a, 'for (let n = 0; n < 40; n += 1) await t.press("Tab"); return "all of them";')).toContain("all of them");
    expect(await keyboardAt(app)).toBe(page.url());

    // Two batches that an agent sends at once into its page go one after the other, letter for letter.
    await ofB!.evaluate(() => {
      for (const [n, id] of ["first", "second"].entries()) {
        const field = document.createElement("input");
        field.id = id;
        field.style.cssText = "position:fixed;left:40px;width:300px;height:40px;z-index:99999;top:" + (100 + n * 60) + "px";
        document.body.append(field);
      }
    });
    const spell = (y: number, word: string) => cellCall("await t.observe(); await t.click({ x: 120, y: " + y + ' }); for (const c of "' + word + '") await t.type(c);');
    await rig.tell(b, [spell(120, "가나다라마바사"), { ...spell(180, "abcdefg"), beside: true }]);
    await expect(ofB!.locator("#first")).toHaveValue("가나다라마바사");
    await expect(ofB!.locator("#second")).toHaveValue("abcdefg");
    await ofB!.evaluate(() => { for (const id of ["first", "second"]) document.getElementById(id)!.remove(); });

    // Nothing that leaves the page.
    for (const code of ['await t.navigate("https://example.com")', "await t.reload()", 'await t.evaluate("1")', "await t.close()"]) expect(await cell(a, code), code).toContain("unsupported_op");

    // Whatever GOAT draws over the app, the app goes away for it.
    await page.keyboard.press("ControlOrMeta+k");
    await expect.poll(async () => (await drawn(app)).length).toBe(0);
    expect(await sight(), "covered").toEqual(["visible"]);
    await page.keyboard.press("Escape");
    await expect.poll(async () => (await drawn(app)).length).toBe(1);

    // What the person does in the app ends what its agent does there, whatever that is.
    await ofA!.evaluate(() => {
      const field = document.createElement("input");
      field.id = "of-the-person";
      field.style.cssText = "position:fixed;left:40px;top:120px;width:300px;height:40px;z-index:99999";
      document.body.append(field);
    });
    const field = ofA!.locator("#of-the-person");
    const [view] = await drawn(app);
    const intoField = () => pressAt(app, view!.x + 120, view!.y + 140);
    /** As long as the cursor of the person stands in a text, no agent comes back. */
    const outOfField = () => pressAt(app, view!.x + 8, view!.y + 320);
    const agentComesBack = async () => {
      await outOfField();
      await expect(field, "the person left the text").not.toBeFocused();
      await expect.poll(() => cell(a, 'return "let in";'), { intervals: [500] }).toContain("let in");
    };
    /** Between the two halves of an agent's press, the step cannot know what it did and says only that. The next one is refused. */
    const isStopped = async (answer: Promise<string>, what: string) => {
      const text = await answer;
      if (!text.includes("unknown_outcome")) expect(text, what).toContain("user_in_control");
      expect(await cell(a, 'return "let in";'), what).toContain("user_in_control");
    };
    for (const step of ["keydown", "mousedown"] as const) {
      const interrupted = await atWork(a, ofA!, step);
      await intoField();
      await isStopped(interrupted.answer, step);
      await expect.poll(() => keyboardAt(app)).toContain("/app-page?");
      await agentComesBack();
    }
    // The keyboard is still in the app. A key of the person there ends the agent's work as well.
    const overtaken = await atWork(a, ofA!);
    await pressKey("Escape");
    await isStopped(overtaken.answer, "Escape");
    await intoField();
    await typeText("the person goes on", 28);
    await expect(field).toHaveValue("the person goes on");
    // discipline-allow: test-fixed-sleep longer than the pause after which an agent comes back to a page without a cursor
    await page.waitForTimeout(25_000);
    expect(await cell(a, 'return "let in";'), "the person thinks").toContain("user_in_control");

    // A notice over the app hides it, and the person goes on typing there.
    await page.evaluate(() => {
      const notice = document.createElement("div");
      notice.id = "notice-of-goat";
      notice.style.cssText = "position:fixed;inset:0;z-index:99999;background:#888";
      document.body.append(notice);
    });
    await expect.poll(async () => (await drawn(app)).length).toBe(0);
    await typeText(" behind a notice", 28);
    await expect(field).toHaveValue("the person goes on behind a notice");
    await page.evaluate(() => document.getElementById("notice-of-goat")!.remove());
    await expect.poll(async () => (await drawn(app)).length).toBe(1);

    // A dialog of GOAT that waits for the keyboard gets it out of the app.
    await page.keyboard.press("ControlOrMeta+k");
    await expect.poll(() => keyboardAt(app)).toBe(page.url());
    await page.keyboard.press("Escape");
    await expect.poll(async () => (await drawn(app)).length).toBe(1);
    await expect.poll(() => keyboardAt(app), "the person goes on in the app").toContain("/app-page?");

    // What a command of GOAT opened gets the keys, also when the palette gives the focus back to the app after that.
    await field.fill("");
    await intoField();
    await expect.poll(() => keyboardAt(app)).toContain("/app-page?");
    expect(await page.evaluate(() => document.hasFocus()), "GOAT's window knows that the person is not there").toBe(false);
    await pressKey("ControlOrMeta+k");
    await expect(page.locator('[data-command-palette="true"] input:focus')).toHaveCount(1);
    await typeText("Find in thread", 28);
    await expect(page.locator('[data-command-palette="true"]').getByText("Find in thread").first()).toBeVisible();
    await pressKey("Enter");
    await typeText("words for the search", 60);
    await page.waitForTimeout(600);
    await typeText(" and more", 60);
    expect(await field.inputValue(), "nothing of it goes to the app").toBe("");
    await expect(page.locator("[data-thread-find-bar] input").first()).toHaveValue(/search and more$/);
    await pressKey("Escape");

    // A jump to another thread takes the page away, and the person goes on in the message there.
    await intoField();
    await expect.poll(() => keyboardAt(app)).toContain("/app-page?");
    // The list has the thread that did something last on top.
    const [rowA, rowB] = await Promise.all(["Agent A", "Agent B"].map((title) => page.getByText(title, { exact: true }).first().boundingBox()));
    await pressKey(rowB!.y < rowA!.y ? "ControlOrMeta+1" : "ControlOrMeta+2");
    await page.waitForTimeout(600);
    await typeText("for the other thread", 28);
    await expect(message).toHaveText("for the other thread");
    expect(await field.inputValue()).toBe("");
    await page.getByText("Agent A", { exact: true }).first().click();
    await expect.poll(async () => (await drawn(app)).length).toBe(1);

    // An agent's reload does nothing to GOAT, also right after the person typed there. Only macOS shows the menu such a key.
    await page.evaluate(() => { Object.assign(window, { isSameWindow: true }); });
    await intoField();
    await typeText("x", 28);
    await agentComesBack();
    expect(await cell(a, 'await t.press("Ctrl+r"); return "pressed";')).toContain("pressed");
    expect(await page.evaluate(() => "isSameWindow" in window), "the window did not load again").toBe(true);

    // No file of the app reaches the disk, whoever presses and also when something gets past its sandbox. Every session here
    // would write what it is given, and a session without the rules of app pages does.
    const files = join(rig.dir, "downloads");
    mkdirSync(files);
    await app.evaluate(({ BrowserWindow, session }, folder) => {
      const ofApp = (BrowserWindow.getAllWindows().flatMap((win) => win.contentView.children).find((view) => view.getVisible()) as Electron.WebContentsView).webContents.session;
      const tries = { app: 0, plain: 0 };
      for (const [name, each] of [["app", ofApp], ["plain", session.fromPartition("plain")]] as const) {
        each.on("will-download", (_event, item) => { tries[name] += 1; item.setSavePath(folder + "/" + name + ".txt"); });
      }
      Object.assign(globalThis, { tries, sessions: { app: ofApp, plain: session.fromPartition("plain") } });
    }, files);
    const tries = () => app.evaluate(() => (globalThis as unknown as { tries: { app: number; plain: number } }).tries);
    await ofA!.evaluate(() => {
      const link = document.createElement("a");
      link.textContent = "save";
      link.download = "of-the-app.txt";
      link.href = URL.createObjectURL(new Blob(["words"]));
      link.style.cssText = "position:fixed;left:40px;top:200px;width:300px;height:40px;z-index:99999;background:#fff";
      link.addEventListener("click", () => { (window as unknown as { pressed: number }).pressed = ((window as unknown as { pressed?: number }).pressed ?? 0) + 1; });
      document.body.append(link);
    });
    const pressed = () => ofA!.evaluate(() => (window as unknown as { pressed?: number }).pressed ?? 0);
    await agentComesBack();
    expect(await cell(a, "await t.observe(); await t.click({ x: 120, y: 220 });")).toMatch(/status\W+completed/);
    await expect.poll(pressed).toBe(1);
    await pressAt(app, view!.x + 120, view!.y + 220);
    await expect.poll(pressed).toBe(2);
    expect(await tries(), "the sandbox of the app lets neither press start one").toEqual({ app: 0, plain: 0 });
    await app.evaluate(() => {
      const { sessions } = globalThis as unknown as { sessions: Record<"app" | "plain", Electron.Session> };
      for (const each of [sessions.app, sessions.plain]) each.downloadURL("data:text/plain,words");
    });
    await expect.poll(() => readdirSync(files)).toEqual(["plain.txt"]);
    await expect.poll(tries, "the session stops the one that gets past it").toEqual({ app: 1, plain: 1 });

    // A page that was closed only stores what was done in it last. Its agent stops there, and gets the same page when it opens it again.
    await agentComesBack();
    const closing = await atWork(a, ofA!, "mousedown");
    await page.locator("[data-right-panel-tab]", { hasText: CANVAS.name }).locator('button[aria-label^="Close"]').click();
    expect(await closing.answer).toContain("app_page_closing");
    expect(await sight(), "about to end").toEqual(["hidden", "hidden"]);
    expect(await cell(a, 'return "let in";')).toContain("let in");
    // discipline-allow: test-fixed-sleep longer than any page that ends goes on
    await page.waitForTimeout(5_000);
    expect(ofA!.isDetached(), "the page goes on").toBe(false);
    expect(await sight()).toEqual(["visible", "hidden", "visible"]);
    expect(await cell(a, "await t.observe(); await t.click({ x: 8, y: 320 });")).toMatch(/status\W+completed/);

    // An agent that closes the app right after its own step loses nothing of it, here in the page where the person never typed.
    // A script that sets a slider tells the page nothing, and what the agent typed is no word of the person, which would keep
    // the app open.
    const close = { path: "goat_apps.manage", args: { action: "close", args: { appId: CANVAS.id }, clientRequestId: "" } };
    for (const [type, step, value] of [["range", String.raw`await t.setValue(Number(/\[(\d+)\] slider/.exec(JSON.stringify(seen))[1]), "7");`, "7"], ["text", 'await t.click({ x: 120, y: 120 }); await t.type("늦게");', "늦게"]] as const) {
      const frame = type === "range" ? ofB! : (await pagesOf(app, 3)).at(-1)!;
      await frame.evaluate((kind) => {
        const late = document.createElement("input");
        late.id = "late";
        late.type = kind;
        late.style.cssText = "position:fixed;left:40px;top:100px;width:300px;height:40px;z-index:99999";
        // discipline-allow: test-fixed-sleep the app stores a while after a change, as GOAT Canvas does
        late.addEventListener("input", () => { setTimeout(() => void window.goat.storage.set("late-" + kind, late.value, {}), 900); });
        document.body.append(late);
      }, type);
      const [did, closed] = await rig.tell(b, [cellCall("const seen = await t.observe(); " + step), { ...close, args: { ...close.args, clientRequestId: randomUUID() } }]);
      expect(did!.text, type).toMatch(/status\W+completed/);
      expect(closed!.ok, type + ": " + closed!.text).toBe(true);
      await expect.poll(async () => (await stored(mine!, "late-" + type))?.value, type).toBe(value);
      await pagesOf(app, 2);
      expect(await cell(b, 'return "let in";')).toContain("let in");
    }

    // The switch of the app for agents ends a batch in the middle, and lets nobody in again.
    const switched = await atWork(b, (await pagesOf(app, 3)).at(-1)!, "mousedown");
    await rig.rpc("set_permissions", { appId: CANVAS.id, permissions: { localAgent: false, bots: false } });
    expect(await switched.answer).toContain("app_not_available");
    expect(await cell(b, "return 1;")).toContain("app_not_available");
    expect(readdirSync(files), "still no file of the app").toEqual(["plain.txt"]);
  } finally {
    // A window that is asked to close waits for the person while an agent is still at work, as after a failure.
    // discipline-allow: test-fixed-sleep the test's own ceiling for a window that does not close, nothing waits for it
    await app.evaluate(({ app }) => { setTimeout(() => app.exit(0), 10_000); }).catch(() => undefined);
    await rig.stop();
  }
});

test("the full tab of an app passes GOAT's shortcuts, and says when the app stopped @desktop", async ({}) => {
  const rig = new AppsRig("view");
  const page = await rig.startDesktop({ GOAT2_APP_PAGE_VIEWS: "1", ...(process.env.DISPLAY && { DISPLAY: process.env.DISPLAY }) });
  const app = rig.desktop!;
  await withoutPretence(page);
  try {
    await page.getByRole("button", { name: /Continue without signing in|로그인 없이/ }).click();
    await hub(page);
    await page.locator('[data-catalog-install="' + CANVAS.id + '"]').click();
    await page.locator('[data-sidebar-app="' + CANVAS.id + '"]').click();
    const canvas = (await pagesOf(app, 1))[0]!;
    await canvasSaved(canvas);
    await expect.poll(async () => (await drawn(app)).length).toBe(1);
    const [view] = await drawn(app);
    await pressAt(app, view!.x + view!.width / 2, view!.y + view!.height - 30);
    await expect.poll(() => keyboardAt(app)).toContain("/app-page?");
    // The key of a browser tab's address bar is the app's, and GOAT's menu works, such as its zoom.
    const zoom = () => app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows().find((win) => win.isVisible())!.webContents.getZoomFactor());
    await pressKey("ControlOrMeta+l");
    await pressKey("ControlOrMeta+=");
    await expect.poll(zoom).toBeGreaterThan(1);
    await pressKey("ControlOrMeta+0");
    await expect.poll(zoom).toBe(1);
    expect(await keyboardAt(app), "none of them takes the person out").toContain("/app-page?");
    await pressKey("ControlOrMeta+Shift+/");
    await expect(page.getByRole("dialog")).toHaveCount(1);
    await expect.poll(() => keyboardAt(app)).toBe(page.url());
    await pressKey("Escape");
    await expect.poll(async () => (await drawn(app)).length).toBe(1);
    await expect.poll(() => keyboardAt(app), "the person goes on in the app").toContain("/app-page?");

    // At every zoom of GOAT, and light or dark as GOAT is, whatever the system says.
    for (const factor of [0.83, 0.91, 1.1, 1.2, 1.31, 1]) {
      await app.evaluate(({ BrowserWindow }, to) => BrowserWindow.getAllWindows().find((win) => win.isVisible())!.webContents.setZoomFactor(to), factor);
      await expect.poll(() => app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows().flatMap((win) => win.contentView.children).filter((each) => each.getVisible())
        .map((each) => Math.round((each as Electron.WebContentsView).webContents.getZoomFactor() * 100))), "drawn at " + factor).toEqual([Math.round(factor * 100)]);
    }
    await canvas.page().emulateMedia({ colorScheme: null });
    for (const colorScheme of ["dark", "light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      await expect.poll(() => canvas.evaluate(() => matchMedia("(prefers-color-scheme: dark)").matches), "GOAT is " + colorScheme).toBe(colorScheme === "dark");
    }

    // Whoever was in the app before another program goes on there, and whoever presses into GOAT to come back is in GOAT.
    await canvas.evaluate(() => {
      const late = document.createElement("input");
      late.id = "field";
      late.style.cssText = "position:fixed;left:40px;top:100px;width:300px;height:40px;z-index:99999";
      document.body.append(late);
    });
    const field = canvas.locator("#field"), at = (await field.boundingBox())!;
    const other = (act: "open" | "focus" | "destroy") => app.evaluate(async ({ BrowserWindow }, what) => {
      const held = globalThis as unknown as { other: Electron.BrowserWindow };
      if (what === "open") held.other = new BrowserWindow({ x: 1_300, y: 700, width: 200, height: 120 });
      if (what === "destroy") held.other.destroy();
      else held.other.focus();
    }, act);
    const isElsewhere = () => app.evaluate(() => (globalThis as unknown as { other: Electron.BrowserWindow }).other.isFocused());
    await pressAt(app, view!.x + at.x + 20, view!.y + at.y + 20);
    await typeText("one", 28);
    await other("open");
    await expect.poll(isElsewhere).toBe(true);
    await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows().find((win) => win.contentView.children.length > 0)!.focus());
    await expect.poll(() => keyboardAt(app), "the person is back in the app").toContain("/app-page?");
    await typeText(" two", 28);
    await expect(field).toHaveValue("one two");
    await other("focus");
    await expect.poll(isElsewhere).toBe(true);
    const threads = (await page.getByRole("button", { name: "Threads" }).first().boundingBox())!;
    await pressAt(app, threads.x + threads.width / 2, threads.y + threads.height / 2);
    await expect.poll(isElsewhere).toBe(false);
    // macOS uses up the first press to bring the window to the front.
    if (process.platform === "darwin") await pressAt(app, threads.x + threads.width / 2, threads.y + threads.height / 2);
    await typeText("zz", 100);
    expect(await field.inputValue(), "nothing of it goes into the app").toBe("one two");
    expect(await keyboardAt(app)).toBe(page.url());
    await other("destroy");
    await page.locator("[data-rail-apps]").click();
    await page.locator('[data-sidebar-app="' + CANVAS.id + '"]').click();
    await expect.poll(async () => (await drawn(app)).length).toBe(1);

    await app.evaluate(({ webContents }) => {
      const { frames } = webContents.getAllWebContents().find((contents) => contents.getURL().includes("/app-page?"))!.mainFrame;
      process.kill(frames[0]!.osProcessId, "SIGKILL");
    });
    const notice = page.locator("[data-goat-app-open-error]");
    await expect(notice).toBeVisible();
    await expect.poll(async () => (await drawn(app)).length, "nothing blank lies over the notice").toBe(0);
    await notice.getByRole("button").click();
    await canvasSaved((await pagesOf(app, 1))[0]!);
    await expect.poll(async () => (await drawn(app)).length).toBe(1);
  } finally {
    await rig.stop();
  }
});
