import assert from "node:assert/strict";
import { it } from "node:test";
import { closeWhenStored, finishWindows, goesOn, putWindowsAway } from "./finishWindows.ts";

it("does not wait for good for a window that never answers", async (test) => {
  test.mock.timers.enable({ apis: ["setTimeout"] });
  const window = { isDestroyed: () => false, executeJavaScript: () => new Promise<never>(() => {}) };
  let isDone = false;
  let asked = 0;
  const healthy = { isDestroyed: () => false, executeJavaScript: async () => { asked += 1; } };
  const done = finishWindows([window, healthy]).then(() => { isDone = true; });
  test.mock.timers.tick(4_499);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(isDone, false);
  test.mock.timers.tick(1);
  await done;
  // Right after it only the window that answers is asked again.
  await finishWindows([window, healthy]);
  assert.equal(asked, 2);
});

type Listener = (event: { preventDefault(): void }) => void;
function fakeWindow({ isFullScreen = false, isVisible = true } = {}) {
  const did: string[] = [], listeners = new Map<string, Listener[]>();
  const on = (name: string, listener: Listener) => { listeners.set(name, [...(listeners.get(name) ?? []), listener]); };
  const stored = Promise.withResolvers<void>();
  const at = { isVisible, isFullScreen };
  const emit = (name: string) => {
    let isPrevented = false;
    for (const listener of listeners.get(name) ?? []) listener({ preventDefault: () => { isPrevented = true; } });
    return isPrevented;
  };
  const win = {
    on, once: on, isDestroyed: () => false, isVisible: () => at.isVisible, isFullScreen: () => at.isFullScreen,
    // macOS can say that the window is shown while it leaves full screen.
    setFullScreen: () => { did.push("leaves full screen"); setImmediate(() => { emit("show"); at.isFullScreen = false; emit("leave-full-screen"); }); },
    hide: () => { at.isVisible = false; did.push("hides"); }, show: () => { at.isVisible = true; did.push("shows"); },
    close: () => { if (!emit("close")) did.push("ends"); },
    webContents: {
      once: on, isDestroyed: () => false, setBackgroundThrottling: () => {},
      executeJavaScript: (script: string) => {
        did.push(/goat2:[a-z-]+/.exec(script)![0]);
        return script.includes("before-close") ? stored.promise : Promise.resolve();
      },
    },
  };
  return { win: win as unknown as Parameters<typeof closeWhenStored>[0], did, at, stored };
}
const turn = async () => { for (let n = 0; n < 9; n++) await new Promise((resolve) => setImmediate(resolve)); };

it("takes a closed window away at once, and ends it when its apps are done", async () => {
  const { win, did, stored } = fakeWindow({ isFullScreen: true });
  let hasWaited = false, away = 0;
  closeWhenStored(win, { hasWaited: () => hasWaited, onAway: () => { away += 1; } });
  win.close();
  win.close();
  await turn();
  // An update that does not come after all says this to every window.
  goesOn(win.webContents);
  assert.deepEqual([did, away], [["goat2:before-close", "leaves full screen", "hides"], 1]);
  stored.resolve();
  await turn();
  assert.deepEqual(did.slice(3), ["ends"]);
  // At the end of a quit every window had its time.
  const last = fakeWindow();
  closeWhenStored(last.win, { hasWaited: () => hasWaited, onAway: () => {} });
  hasWaited = true;
  last.win.close();
  assert.deepEqual(last.did, ["ends"]);
});

it("keeps a closed window that is shown again before it ended, also when the system says nothing of it", async (test) => {
  test.mock.timers.enable({ apis: ["setInterval"] });
  const { win, did, at, stored } = fakeWindow();
  closeWhenStored(win, { hasWaited: () => false, onAway: () => {} });
  win.close();
  at.isVisible = true;
  test.mock.timers.tick(50);
  await turn();
  assert.deepEqual(did, ["goat2:before-close", "hides", "goat2:shown-again"]);
  stored.resolve();
  win.close();
  await turn();
  assert.equal(did.at(-1), "ends");
});

for (const first of ["close", "quit"]) it("keeps every window away in a quit, whoever shows one again or opens one, and brings them back when the quit fails, seen first by the " + first, async (test) => {
  test.mock.timers.enable({ apis: ["setInterval"] });
  const [seen, minimized, closed, opened] = [fakeWindow(), fakeWindow({ isVisible: false }), fakeWindow(), fakeWindow()];
  const windows = [seen.win, minimized.win, closed.win];
  // The person closed this one just before, and shows it again during the quit.
  closeWhenStored(closed.win, { hasWaited: () => false, onAway: () => {} });
  closed.win.close();
  if (first === "quit") test.mock.timers.tick(20);
  let back: (() => void) | undefined;
  void putWindowsAway(() => windows).then((done) => { back = done; });
  minimized.stored.resolve();
  if (first === "quit") test.mock.timers.tick(30);
  seen.at.isVisible = closed.at.isVisible = true;
  test.mock.timers.tick(20);
  test.mock.timers.tick(30);
  await turn();
  assert.deepEqual([back, closed.did.includes("goat2:shown-again")], [undefined, false]);
  seen.stored.resolve();
  closed.stored.resolve();
  await turn();
  // The host still takes its time to end.
  windows.push(opened.win);
  seen.at.isVisible = true;
  test.mock.timers.tick(50);
  assert.deepEqual([seen, minimized, closed, opened].map(({ at }) => at.isVisible), [false, false, false, false]);
  back!();
  assert.deepEqual([seen, closed, opened].map(({ at, did }) => [at.isVisible, did.at(-1)]), Array(3).fill([true, "goat2:shown-again"]));
  assert.deepEqual(minimized.did, ["goat2:before-close", "goat2:shown-again"]);
  test.mock.timers.tick(500);
  assert.equal(seen.at.isVisible, true);
});
