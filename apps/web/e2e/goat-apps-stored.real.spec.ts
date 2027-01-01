// discipline-allow: test-no-duplicate-sibling-file What happens between the answer to an agent and the store. The suite of threads is at its size.
// discipline-allow: test-bloat-ratio It proves host, window, agent and the page of an app together. No unit suite can.
// An edit that an agent was told is done has to be there again, whatever ends the page right after the answer. GOAT Canvas at
// its pinned commit, in the window of the desktop app (GOAT2_E2E_WINDOW=electron). On Linux it needs an X server (DISPLAY).
import { existsSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { expect, type Frame, type Page } from "@playwright/test";
import type { AgentAnswer, AppsRig } from "./support/goatAppsHost.ts";
import { CANVAS, frameOf, goat, install, localApp, ready, said, shot, show, stored, storedKeys, test } from "./support/goatApps.ts";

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
async function twoThreads(page: Page, rig: AppsRig, where: string) {
  await install(rig, CANVAS);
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

/** Where a text is stored, read from the files of the host. */
function placesOf(rig: AppsRig, text: string): string[] {
  const dir = join(rig.dataDir, "apps/kv");
  if (!existsSync(dir)) return [];
  return readdirSync(dir).filter((name) => name.endsWith(".sqlite")).flatMap((name) => {
    const db = new DatabaseSync(join(dir, name), { readOnly: true, timeout: 2_000 });
    try {
      // The file is there a moment before its table.
      if (!db.prepare("SELECT 1 FROM sqlite_master WHERE name = 'kv'").get()) return [];
      return db.prepare("SELECT key FROM kv WHERE instr(value, ?) > 0").all(text).map(({ key }) => String(key));
    } finally {
      db.close();
    }
  });
}
/** A conflict copy is not the design. */
const isInDesign = (rig: AppsRig, text: string) => placesOf(rig, text).some((key) => !key.startsWith("conflict/"));
async function becomesStored(page: Page, rig: AppsRig, text: string): Promise<boolean> {
  for (let tries = 0; tries < 24 && !isInDesign(rig, text); tries++) await page.waitForTimeout(250);
  if (!isInDesign(rig, text)) console.log("NOT IN THE DESIGN: " + text + " " + (placesOf(rig, text).join() || "nowhere"));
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
    // As the desktop app asks before it quits.
    await page.evaluate(() => { window.dispatchEvent(new CustomEvent("goat2:before-quit", { detail: { waits: [] } })); });
    await expect(page.getByText("GOAT is saving your apps")).toBeVisible();
    await shot(page, "apps-saving-" + colorScheme);
    await expect(page.getByText("GOAT is saving your apps")).toHaveCount(0);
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

// Only the desktop app quits with its host.
if (process.env.GOAT2_E2E_WINDOW === "electron") test("an edit that was answered with ok is kept when GOAT quits right after it", async ({ page, rig }) => {
  // Out of sight a page takes longest to store, and the host ends about a second after the quit.
  const { second, layer } = await twoThreads(page, rig, "out of sight");
  await storedDesign(page, rig, second, layer);
  isOk((await rig.tell(second, [rename(layer, "Quit right after.")]))[0]);
  await rig.quitDesktop();
  expect(isInDesign(rig, "Quit right after.")).toBe(true);
});
