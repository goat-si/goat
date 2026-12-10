import assert from "node:assert/strict";
import test from "node:test";
import { runInNewContext } from "node:vm";
import type { WebContents } from "electron";
import { cancelRendererRestart, prepareRendererRestart } from "./updateRendererDrafts.ts";

function renderer(ready: boolean, volatile = false) {
  const window = new EventTarget();
  const document = { documentElement: { inert: false } };
  window.addEventListener("goat2:before-update-restart", (event) => {
    (event as CustomEvent<{ ready: boolean }>).detail.ready = ready;
    if (volatile) event.preventDefault();
  });
  const contents = {
    isDestroyed: () => false,
    executeJavaScript: async (script: string) => runInNewContext(script, { window, document, CustomEvent }),
  } satisfies Pick<WebContents, "isDestroyed" | "executeJavaScript">;
  return { contents, root: document.documentElement };
}

test("an unready window or RAM-only draft aborts the handoff and releases every frozen window", async () => {
  for (const blocked of [renderer(false), renderer(true, true)]) {
    const safe = renderer(true);
    assert.equal(await prepareRendererRestart([safe.contents]), true);
    assert.equal(safe.root.inert, true);
    assert.equal(await prepareRendererRestart([safe.contents, blocked.contents]), false);
    assert.equal(safe.root.inert, false);
    assert.equal(blocked.root.inert, false);
  }
});

test("rechecking freezes new windows and cancellation restores their previous input state", async () => {
  const first = renderer(true), second = renderer(true);
  second.root.inert = true;
  assert.equal(await prepareRendererRestart([first.contents]), true);
  assert.equal(await prepareRendererRestart([first.contents, second.contents]), true);
  await cancelRendererRestart([]);
  assert.equal(first.root.inert, false);
  assert.equal(second.root.inert, true);
});
