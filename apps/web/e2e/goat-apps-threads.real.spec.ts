// discipline-allow: test-no-duplicate-sibling-file The cases of two threads. The other suite of apps is at its size limit.
// discipline-allow: test-bloat-ratio It proves host, window, agents and the page of an app together, also in the desktop app, where a press into that page and its focus cross processes. No unit suite can.
// An app belongs to the thread it was opened in, on a real host with two threads and GOAT Canvas at its pinned commit.
// The small headless browser of Playwright proves nothing about focus, visibility or frames: an app has no process of its own
// there. Those cases count in the window of the desktop app (GOAT2_E2E_WINDOW=electron) and in a full Google Chrome
// (GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH).
import { type CDPSession, expect, type Frame, type Locator, type Page } from "@playwright/test";
import type { AgentAnswer, AppsRig } from "./support/goatAppsHost.ts";
import { type App, CANVAS, canvasSaved, frameOf, frameSelector, goat, hub, install, localApp, openTab, pageIn, ready, retype, said, shot, show, stored, storedKeys, test } from "./support/goatApps.ts";

test.describe("threads", () => {
  const DRAWING = "Drawing thread", OTHER = "Other thread";
  const PAD: App = { id: "scratchpad", name: "Notes scratchpad", repoUrl: "", commitSha: "" };
  const dock = (page: Page) => page.locator("[data-goat-app-dock]");
  const layer = (frame: Frame, text: string) => frame.locator("[data-layer-id]", { hasText: new RegExp("^" + text + "$") });
  const find = (query: string) => ({ path: "app.goat_canvas.find_layers", args: { query } });
  const rename = (nodeId: string, text: string) => ({ path: "app.goat_canvas.patch_layers", args: { ops: [{ op: "update_text", nodeId, text }] } });
  const open = (appId: string) => ({ path: "goat_apps.manage", args: { action: "open", args: { appId }, clientRequestId: "open-" + appId } });
  const idOf = (answer: AgentAnswer | undefined) => {
    const id = /\\*"id\\*":\\*"([^"\\]+)/.exec(answer?.text ?? "")?.[1];
    expect(id, said(answer)).toBeTruthy();
    return id!;
  };
  const revOf = (answer: AgentAnswer | undefined) => {
    const rev = /\\*"rev\\*":(\d+)/.exec(answer?.text ?? "")?.[1];
    expect(rev, said(answer)).toBeTruthy();
    return Number(rev);
  };
  /** Two threads of the owner, and a window that shows the second one. */
  async function twoThreads(page: Page, rig: AppsRig) {
    const [drawing, other] = [await rig.agent([], { title: DRAWING }), await rig.agent([], { title: OTHER })].map(({ threadId }) => threadId);
    await goat(page, rig);
    await page.getByRole("button", { name: "Threads" }).first().click();
    await show(page, OTHER);
    return { drawing: drawing!, other: other! };
  }
  async function scratchpad(rig: AppsRig) {
    const { path, edit } = localApp(rig, PAD.id);
    edit("dist/index.html", (text) => text.replace("Notes</main>", "<textarea aria-label='Draft'></textarea></main>"));
    await rig.rpc("install_local", { path, bundleId: (await rig.rpc("preview_local", { path })).json.bundleId });
  }

  /** Wants the focus every millisecond, in the way of the button that was pressed last. */
  async function grabber(rig: AppsRig) {
    const { path, edit } = localApp(rig, "grabber");
    const ways = ["focus", "window", "label", "validity", "dialog", "forged", "nothing", "later"];
    edit("dist/index.html", (text) => text.replace("</main>", "</main>" + ways.map((way) => "<button>" + way + "</button>").join("")
      + "<input id=field><label for=field id=name>Name</label><form id=form><input required></form><dialog id=box><input></dialog>").replace("<script>", "<script>let way = 'focus'; window.got = '';"
      + "addEventListener('keydown', (e) => { got += e.key; }, true); addEventListener('compositionupdate', (e) => { got += e.data; }, true);"
      + "const grab = { focus: () => field.focus(), window: () => window.focus(), label: () => document.getElementById('name').click(), validity: () => form.reportValidity(), dialog: () => { box.close(); box.showModal(); } };"
      + "for (const button of document.querySelectorAll('button')) button.onclick = () => { way = button.textContent; got = ''; };"
      // Takes the port it can reach, says there what would give it the keyboard, and hides that it was not pressed.
      + "let port; grab.forged = () => { if (port) for (const said of [0, 'focus', { type: 'goat.page.input', changed: false, pressed: true }]) port.postMessage(said); grab.dialog(); };"
      + "document.querySelectorAll('button')[5].addEventListener('click', () => { const get = Map.prototype.get, call = Function.prototype.call; Map.prototype.get = function (key) { if (window.event?.target instanceof MessagePort) port = window.event.target; return Reflect.apply(get, this, [key]); };"
      + "goat.storage.keys(''); document.hasFocus = () => true; Function.prototype.call = function (...args) { if (['focus', 'showModal'].includes(this.name)) window.native = this; return Reflect.apply(call, this, args); }; Object.defineProperty(Event.prototype, 'target', { get: () => null }); });"
      + "grab.later = grab.nothing = () => {}; document.querySelector('button:last-of-type').addEventListener('click', () => setTimeout(() => box.showModal(), 900));"
      // Answers every change of an attribute with a call that moves the focus, which must not change an attribute itself.
      + "new MutationObserver(() => field.select()).observe(document, { attributes: true, subtree: true });"
      + "setInterval(() => grab[way](), 1); grab.focus();"));
    await rig.rpc("install_local", { path, bundleId: (await rig.rpc("preview_local", { path })).json.bundleId });
  }

  /** Types without a pause, as fast as a person who types very fast, and then a syllable with an input method. */
  async function types(page: Page, keys: CDPSession, words: string) {
    for (const letter of words) { await page.keyboard.type(letter); await page.waitForTimeout(8); }
    for (const text of ["ㅎ", "하", "한", "한ㄱ", "한그", "한글"]) {
      await keys.send("Input.imeSetComposition", { text, selectionStart: text.length, selectionEnd: text.length });
      await page.waitForTimeout(12);
    }
    await keys.send("Input.insertText", { text: "한글" });
  }
  const all = "ControlOrMeta+a";
  const textOf = async (message: Locator) => (await message.textContent())?.replaceAll("\u00a0", " ");

  test("an agent opens an app in its own thread, and nothing changes where the person is", async ({ page, rig }) => {
    await install(rig, CANVAS);
    const { drawing } = await twoThreads(page, rig);
    const composer = page.getByRole("textbox", { name: "Message" });
    await composer.click();
    const opened = rig.tell(drawing, [open(CANVAS.id), find("Choose Team")]);
    for (const word of "typed while the other thread opens its canvas".split(" ")) {
      await page.keyboard.type(word + " ");
      await page.waitForTimeout(150);
    }
    const answers = await opened;
    expect(answers.map((answer) => answer.ok), JSON.stringify(answers)).toEqual([true, true]);
    expect(said(answers[0])).toMatch(/isOpenNow\W+true/);
    await expect(composer).toContainText("typed while the other thread opens its canvas");
    await expect(composer).toBeFocused();
    await expect(dock(page)).toHaveCount(0);
    await show(page, DRAWING);
    await ready(await frameOf(page, CANVAS), CANVAS);
    await show(page, OTHER);
    await expect(dock(page)).toHaveCount(0);
  });

  test("an app goes on while the person is elsewhere, and is there again with what was typed", async ({ page, rig }) => {
    await scratchpad(rig);
    const { drawing } = await twoThreads(page, rig);
    await show(page, DRAWING);
    await hub(page);
    await page.locator('[data-open-dock="scratchpad"]').click();
    const pad = await ready(await frameOf(page, PAD), PAD);
    await pad.getByLabel("Draft").fill("typed and never saved");
    for (const leave of [() => show(page, OTHER), () => hub(page), () => page.getByRole("button", { name: "Account and settings" }).click().then(() => page.getByRole("menuitem", { name: /settings/i }).first().click())]) {
      await leave();
      const [said_] = await rig.tell(drawing, [{ path: "app.scratchpad.echo", args: { text: "still here" } }]);
      expect(said_!.text, said(said_)).toContain("still here");
      await page.getByRole("button", { name: "Threads" }).first().click();
      await show(page, DRAWING);
      expect(await pad.getByLabel("Draft").inputValue()).toBe("typed and never saved");
      await expect(page.locator(frameSelector(PAD))).toBeVisible();
    }
    // Nor does it end when the window loses its host, in order or not. The page works again by itself once the host is back.
    // The desktop app starts a host of its own again, and then draws the window again (@desktop).
    for (const end of rig.desktop ? [] : ["SIGTERM", "SIGKILL"] as const) {
      await rig.stopHost(end);
      await expect(page.getByText("Reconnecting").first()).toBeVisible();
      expect(await pad.getByLabel("Draft").inputValue(), end).toBe("typed and never saved");
      await rig.startHost();
      await expect.poll(() => pad.evaluate((note) => window.goat.storage.set("note", note, {}).then(() => "saved", (error: Error) => error.message), end)).toBe("saved");
      const [said_] = await rig.tell(drawing, [{ path: "app.scratchpad.echo", args: { text: "after " + end } }]);
      expect(said_!.text, said(said_)).toContain("after " + end);
      expect(await pad.getByLabel("Draft").inputValue(), end).toBe("typed and never saved");
      await expect(page.locator(frameSelector(PAD))).toBeVisible();
    }
  });

  test("an app that grabs the focus all the time gets nothing of what the person types in another thread", async ({ page, rig }) => {
    await grabber(rig);
    const { drawing } = await twoThreads(page, rig);
    const keys = await page.context().newCDPSession(page);
    // Playwright pretends that every page has the focus, which would hide the fault.
    await keys.send("Emulation.setFocusEmulationEnabled", { enabled: false });
    const composer = page.getByRole("textbox", { name: "Message" });
    const words = "the person types on and on while the app wants the keyboard ";
    const typesOn = async (when: string) => {
      await composer.click();
      await page.keyboard.press(all);
      await types(page, keys, words);
      expect(await textOf(composer), when).toBe(words + "한글");
    };
    const opened = rig.tell(drawing, [{ path: "app.grabber.echo", args: { text: "there" } }]);
    await typesOn("while it loads");
    expect(said((await opened)[0])).toContain("there");
    await typesOn("once it is there");
    // Beside the thread on screen: a question of the app that comes while the person thinks about the next word waits for
    // them, and a press into the app right after a word gives it the keys.
    await show(page, DRAWING);
    await page.getByRole("button", { name: "Toggle right panel" }).click();
    const beside = await frameOf(page, { ...PAD, id: "grabber" });
    await beside.getByRole("button", { name: "later" }).click();
    await composer.click();
    await page.keyboard.press("ControlOrMeta+a");
    await page.keyboard.type("one");
    await expect(beside.locator("#box")).toBeVisible();
    await page.keyboard.type(" two");
    await expect(composer).toHaveText("one two");
    await beside.locator("#box input").click();
    await page.keyboard.type("for the app");
    await expect(beside.locator("#box input")).toHaveValue("for the app");
    await expect(composer).toHaveText("one two");
    await page.keyboard.press("Escape");
    for (const way of ["focus", "window", "label", "validity", "dialog", "forged"]) {
      await show(page, DRAWING);
      const frame = await frameOf(page, { ...PAD, id: "grabber" });
      const got = () => frame.evaluate(() => (window as unknown as { got: string }).got);
      await frame.getByRole("button", { name: way }).click();
      await typesOn("beside the app, right after the person pressed " + way + " in it");
      expect(await got(), way).toBe("");
      await show(page, OTHER);
      await typesOn("in another thread, right after the person pressed " + way + " in it");
      expect(await got(), way).toBe("");
      if (way === "forged") expect(await frame.evaluate(() => "native" in window), "the app got hold of what moves the focus").toBe(false);
      await frame.evaluate("way = 'nothing'; box.close()");
    }
  });

  test("the keys of the person go where they clicked last, into an app beside the thread and back into the message", async ({ page, rig }) => {
    await grabber(rig);
    await twoThreads(page, rig);
    const keys = await page.context().newCDPSession(page);
    await keys.send("Emulation.setFocusEmulationEnabled", { enabled: false });
    await hub(page);
    await page.locator('[data-open-dock="grabber"]').click();
    const app = await frameOf(page, { ...PAD, id: "grabber" }), field = app.locator("#field");
    const composer = page.getByRole("textbox", { name: "Message" });
    await app.getByRole("button", { name: "nothing" }).click();
    for (const wait of [0, 300, 1_000]) {
      const when = wait + " ms after the last letter";
      await composer.click();
      await page.keyboard.press(all);
      await types(page, keys, "one two ");
      await page.waitForTimeout(wait);
      await field.click();
      await page.keyboard.press(all);
      await types(page, keys, "for the app ");
      expect.soft(await field.inputValue(), when).toBe("for the app 한글");
      expect.soft(await textOf(composer), when).toBe("one two 한글");
      await composer.click();
      await page.keyboard.press(all);
      await types(page, keys, "and back ");
      expect.soft(await textOf(composer), when).toBe("and back 한글");
      expect.soft(await field.inputValue(), when).toBe("for the app 한글");
    }
    // An app that is busy when the person presses it gets the keys from then on.
    const place = await field.boundingBox();
    await composer.click();
    await page.keyboard.type("x");
    await app.evaluate(() => { requestAnimationFrame((start) => { while (performance.now() < start + 500); }); });
    await page.mouse.click(place!.x + 20, place!.y + 5);
    await page.keyboard.type("early");
    await app.evaluate(() => undefined);
    await field.press(all);
    await types(page, keys, "late ");
    expect(await field.inputValue()).toBe("late 한글");
    // Without a pointer: the person types, goes into the app with Tab alone and types on.
    await app.getByRole("button", { name: "nothing" }).click();
    await page.getByRole("tab", { name: /Notes grabber/ }).first().click();
    const isThere = () => field.evaluate((element) => document.hasFocus() && document.activeElement === element);
    for (let n = 0; n < 60 && !await isThere(); n++) await page.keyboard.press("Tab");
    await types(page, keys, "by key ");
    expect(await field.inputValue()).toBe("by key 한글");
  });

  test("an app that the person left a moment ago answers its agent, with a picture too, and is whole when they come back at once", async ({ page, rig }) => {
    await install(rig, CANVAS);
    const { drawing } = await twoThreads(page, rig);
    await rig.tell(drawing, [open(CANVAS.id)]);
    await show(page, DRAWING);
    const team = layer(await ready(await frameOf(page, CANVAS), CANVAS), "Choose Team").first();
    /** The picture of a layer as the agent gets it. */
    const picture = async () => {
      const [answer] = await rig.tell(drawing, [{ path: "app.goat_canvas.screenshot", args: { id: "demo-46" } }]);
      const { content } = JSON.parse(answer!.text) as { content: ReadonlyArray<{ type: string; data?: string }> };
      const data = content.find((part) => part.type === "image")?.data;
      expect(data, said(answer).slice(0, 600)).toBeTruthy();
      return data;
    };
    const seen = await picture();
    const place = await team.boundingBox();
    expect(place?.width).toBeGreaterThan(0);
    // Canvas fits its view again when its area changes, also from nothing, and for a frame it is too small. Nobody may see that.
    await team.evaluate((element) => {
      const { width } = element.getBoundingClientRect();
      // Asked before the app moves anything for the next frame, so this is what was painted last.
      const look = () => {
        const now = element.getBoundingClientRect().width;
        if (now > 0 && Math.abs(now - width) > 1) (window as unknown as { wrongAt: number }).wrongAt = Date.now();
        requestAnimationFrame(look);
      };
      look();
    });
    const shell = page.locator('[data-goat-app-thread="' + drawing + '"]');
    await shell.evaluate((element) => {
      let isSeen = true;
      new MutationObserver(() => {
        const { display, opacity } = getComputedStyle(element), sees = display !== "none" && opacity === "1";
        if (sees && !isSeen) (window as unknown as { seenAt: number }).seenAt = Date.now();
        isSeen = sees;
      }).observe(element, { attributeFilter: ["style"] });
    });
    for (let n = 0; n < 3; n++) {
      await page.locator(frameSelector(CANVAS)).click({ position: { x: 300, y: 400 } });
      const before = await team.boundingBox();
      await show(page, OTHER);
      // After a press the page is not drawn for five seconds, so that it cannot take the focus. All of this is within them.
      const isNotDrawn = () => expect(shell).toHaveCSS("display", "none", { timeout: 1_000 });
      await isNotDrawn();
      expect(await picture() === seen, "the same picture as on screen").toBe(true);
      await isNotDrawn();
      await show(page, DRAWING);
      await expect(team).toBeVisible({ timeout: 1_000 });
      await expect(shell).toHaveCSS("opacity", "1", { timeout: 1_000 });
      const seenAt = await page.evaluate(() => (window as unknown as { seenAt?: number }).seenAt);
      expect(await team.boundingBox()).toEqual(before);
      expect(seenAt, "the time at which the page came back").toBeGreaterThan(0);
      expect(await team.evaluate(() => (window as unknown as { wrongAt?: number }).wrongAt ?? 0), "the last frame that was too small").toBeLessThan(seenAt!);
    }
  });

  test("a tool call opens the page of its own thread by itself and uses no other", async ({ page, rig }) => {
    await install(rig, CANVAS);
    const { drawing, other } = await twoThreads(page, rig);
    const [first, twin] = await rig.tell(other, [find("Choose Team"), find("Connect a repository")]);
    expect([first!.ok, twin!.ok], said(first)).toEqual([true, true]);
    await expect(dock(page)).toHaveCount(0);
    const [mine] = await rig.tell(drawing, [find("Choose Team")]);
    expect(mine!.ok, said(mine)).toBe(true);
    await expect(page.locator('iframe[data-goat-app-frame="goat-canvas"]')).toHaveCount(2);
    await expect(dock(page)).toHaveCount(0);
  });

  test("agents of two threads and the person change one design at once, and every page shows all of it", async ({ page, rig }) => {
    await install(rig, CANVAS);
    const { drawing, other } = await twoThreads(page, rig);
    const mine = await openTab(page, CANVAS);
    const [[team], [repository]] = [await rig.tell(drawing, [find("Choose Team")]), await rig.tell(other, [find("Connect a repository")])];
    const pages = async () => {
      const all: Frame[] = [];
      for (const thread of [drawing, other]) all.push(await pageIn(page, '[data-goat-app-thread="' + thread + '"] iframe', "attached"));
      return [mine, ...all];
    };
    const everywhere = async (...texts: string[]) => {
      for (const frame of await pages()) for (const text of texts) await expect(layer(frame, text), text).toHaveCount(1);
    };
    const succeeds = async (...calls: Array<Promise<AgentAnswer[]>>) => {
      const answers = (await Promise.all(calls)).flat();
      expect(answers.map((answer) => answer.ok), JSON.stringify(answers)).toEqual(answers.map(() => true));
      return answers;
    };
    // In different artboards, at the same time, while the person changes a third one.
    await succeeds(
      rig.tell(drawing, [1, 2, 3].map((n) => rename(idOf(team), "Team " + n))),
      rig.tell(other, [1, 2, 3].map((n) => rename(idOf(repository), "Repository " + n))),
      retype(mine, /^Ready for you to review$/, "From the person").then(() => []),
    );
    await everywhere("Team 3", "Repository 3", "From the person");
    // One layer after the other: an agent that knew an older state hears of it, reads again and has its change applied.
    const old = revOf((await rig.tell(other, [find("Team 3")]))[0]);
    await succeeds(rig.tell(drawing, [rename(idOf(team), "Team of the first")]));
    await everywhere("Team of the first");
    const late = (expectedRev: number) => rig.tell(other, [{ ...rename(idOf(team), "Team of both"), args: { ...rename(idOf(team), "Team of both").args, expectedRev } }]);
    const [refused] = await late(old);
    expect(said(refused)).toMatch(/conflict/);
    await everywhere("Team of the first");
    await succeeds(late(revOf((await rig.tell(other, [find("Team of the first")]))[0])));
    await everywhere("Team of both", "Repository 3", "From the person");
    expect((await storedKeys(mine)).filter((key) => key.startsWith("conflict/"))).toEqual([]);
  });

  for (const colorScheme of ["light", "dark"] as const) {
    test("two threads draw in one design while the person goes back and forth, " + colorScheme, async ({ page, rig }) => {
      await install(rig, CANVAS);
      await page.emulateMedia({ colorScheme });
      const { drawing, other } = await twoThreads(page, rig);
      const [, team, repository] = await rig.tell(drawing, [open(CANVAS.id), find("Choose Team"), find("Connect a repository")]);
      const calls = (async () => {
        const answers: AgentAnswer[] = [];
        for (let n = 1; n <= 10; n++) answers.push(...await rig.tell(drawing, [rename(idOf(team), "Drawn " + n)]));
        return answers;
      })();
      let switches = 0;
      for (const done = calls.then(() => true); switches < 20 || !await Promise.race([done, page.waitForTimeout(0)]); switches++) {
        await show(page, switches % 2 ? OTHER : DRAWING);
        await expect(dock(page)).toHaveCount(switches % 2 ? 0 : 1);
      }
      const answers = await calls;
      expect(answers.map((answer) => answer.ok), JSON.stringify(answers)).toEqual(Array(10).fill(true));
      expect(switches).toBeGreaterThanOrEqual(20);

      // Both agents at once, each in the page of its own thread, on the same stored design.
      await rig.tell(other, [open(CANVAS.id)]);
      const both = await Promise.all([rig.tell(drawing, [rename(idOf(team), "From the drawing thread")]), rig.tell(other, [rename(idOf(repository), "From the other thread")])]);
      expect(both.flat().map((answer) => answer.ok), JSON.stringify(both)).toEqual([true, true]);
      for (const title of [DRAWING, OTHER]) {
        await show(page, title);
        const frame = await ready(await frameOf(page, CANVAS), CANVAS);
        await canvasSaved(frame);
        // "Saved" is about what this page changed. The page of the other agent saves by itself, a moment later.
        await expect.poll(async () => {
          const values = await Promise.all((await storedKeys(frame)).map(async (key) => (await stored(frame, key))?.value ?? ""));
          return ["From the drawing thread", "From the other thread"].filter((text) => values.some((value) => value.includes(text)));
        }).toHaveLength(2);
        await expect(layer(frame, "From the drawing thread")).toBeVisible();
        await expect(layer(frame, "From the other thread")).toBeVisible();
        await shot(page, "thread-" + title.split(" ")[0]!.toLowerCase() + "-" + colorScheme);
      }
    });
  }
});
