import assert from "node:assert/strict";
import test from "node:test";
import { runInNewContext } from "node:vm";
import type { WebContents } from "electron";
import { cancelRendererRestart, prepareRendererRestart } from "./updateRendererDrafts.ts";

const turns = async () => { for (let n = 0; n < 9; n++) await new Promise((resolve) => setImmediate(resolve)); };
function renderer(ready: boolean, volatile = false) {
  const window = new EventTarget(), heard: string[] = [];
  const document = { documentElement: { inert: false } };
  window.addEventListener("goat2:before-update-restart", (event) => {
    (event as CustomEvent<{ ready: boolean }>).detail.ready = ready;
    if (volatile) event.preventDefault();
  });
  const stored = Promise.withResolvers<void>();
  for (const name of ["goat2:before-close", "goat2:shown-again"]) window.addEventListener(name, (event) => {
    heard.push(name);
    (event as CustomEvent<{ waits: Promise<void>[] } | null>).detail?.waits.push(stored.promise);
  });
  const contents = {
    isDestroyed: () => false,
    executeJavaScript: async (script: string) => runInNewContext(script, { window, document, CustomEvent, Event }),
  } satisfies Pick<WebContents, "isDestroyed" | "executeJavaScript">;
  return { contents, heard, stored, root: document.documentElement };
}

test("an unready window, a RAM-only draft or a popup with unsaved input aborts the handoff and releases every frozen window", async () => {
  for (const [blocked, leavesPopups] of [[renderer(false), true], [renderer(true, true), true], [renderer(true), false]] as const) {
    const safe = renderer(true);
    safe.stored.resolve();
    assert.equal(await prepareRendererRestart([safe.contents]), true);
    assert.equal(safe.root.inert, true);
    assert.equal(await prepareRendererRestart([safe.contents, blocked.contents], async () => leavesPopups), false);
    assert.equal(safe.root.inert, false);
    assert.equal(blocked.root.inert, false);
    // The apps hear that their window goes only once nothing can stop the update, and that it stays after all.
    assert.deepEqual([safe.heard, blocked.heard], [["goat2:before-close", "goat2:shown-again"], ["goat2:shown-again"]]);
  }
});

test("rechecking freezes new windows and cancellation restores their previous input state", async () => {
  const first = renderer(true), second = renderer(true);
  for (const { stored } of [first, second]) stored.resolve();
  second.root.inert = true;
  assert.equal(await prepareRendererRestart([first.contents]), true);
  assert.equal(await prepareRendererRestart([first.contents, second.contents]), true);
  await cancelRendererRestart([]);
  assert.equal(first.root.inert, false);
  assert.equal(second.root.inert, true);
});

test("the update goes on only once the apps are done, not when it was cancelled meanwhile, and a cancel reaches only the windows it had", async () => {
  const { contents, heard, stored } = renderer(true), closing = renderer(true);
  let answer: boolean | undefined;
  const prepare = () => { void prepareRendererRestart([contents]).then((allowed) => { answer = allowed; }); return turns(); };
  await prepare();
  assert.deepEqual([answer, heard], [undefined, ["goat2:before-close"]]);
  await cancelRendererRestart([closing.contents]);
  assert.deepEqual([heard.at(-1), closing.heard], ["goat2:shown-again", []]);
  stored.resolve();
  await turns();
  assert.equal(answer, false);
  // The same while somebody is asked about a popup. The apps have not heard by then that their window goes.
  const leaves = Promise.withResolvers<boolean>(), asked = prepareRendererRestart([closing.contents], () => leaves.promise);
  await turns();
  await cancelRendererRestart([]);
  leaves.resolve(true);
  assert.deepEqual([await asked, closing.heard, closing.root.inert], [false, ["goat2:shown-again"], false]);
});
