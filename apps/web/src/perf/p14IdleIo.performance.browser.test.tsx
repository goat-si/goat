// P14-6 measurements (docs/design/devlog/2026-12-12-p14-6-composer-idle-io-terminal-reclaim.md), Chromium, real
// localStorage and IndexedDB:
// 1. Draft persistence while typing: 200 keystrokes (one per frame, a pause every 50) into a 48 KiB prompt beside a
//    1.2 MB pasted log (the store keeps up to 1.5 M characters) and ten small drafts. Every task that writes
//    localStorage is timed and tagged timer or idle.
// 2. One IME composition update on a 3,000-line draft: the old empty check (doc.textContent) against the bounded one.
// 3. A terminal drawer with ~200 KB of output: what suspending frees (the surface canvas) and what showing it again
//    costs (replay from the client's buffer), with no new subscription.
import { ThreadId } from "@goat2/contracts";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat2/client/runtime/shared/keybindings";
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { PersistentThreadTerminalDrawer } from "../components/PersistentThreadTerminals.tsx";
import { composerNodeHasText } from "../composer/composerEditorPerf.ts";
import {
  __resetComposerDraftStoreForTests,
  clearComposerDraft,
  flushComposerDraftPersistence,
  setComposerDraftText,
} from "../composer/composerDraftStore.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { installTerminalHost } from "../state/terminal";
import { threadRefOf } from "../terminal/projectScriptRun";
import { useTerminalUiStateStore } from "../terminalUiStateStore";
import { frames, longTaskRecorder } from "../test/mainThreadProbe";

vi.setConfig({ testTimeout: 120_000, expect: { poll: { timeout: 30_000 } } });

// The browser project swaps localStorage for a Map (isolateBrowserStorage.ts); these measurements use the real one,
// taken from a same-origin frame.
const storageFrame = document.createElement("iframe");
document.body.append(storageFrame);
const realStorage = (storageFrame.contentWindow as Window).localStorage;

interface WriteTask {
  /** timer/idle: a callback that wrote (timer) or any idle callback; write: a localStorage write outside both. */
  readonly kind: "timer" | "idle" | "write";
  readonly ms: number;
  readonly bytes: number;
}

function instrumentWrites(): { tasks: WriteTask[]; stop: () => void } {
  const tasks: WriteTask[] = [];
  let writing: { bytes: number } | null = null;
  // A property set on a Storage object stores an item, so the frame's Storage.prototype is wrapped instead.
  const prototype = Object.getPrototypeOf(realStorage) as Storage;
  const setItem = prototype.setItem;
  prototype.setItem = function (this: Storage, key: string, value: string) {
    if (writing) {
      writing.bytes += value.length;
      setItem.call(this, key, value);
      return;
    }
    const started = performance.now();
    setItem.call(this, key, value);
    tasks.push({ kind: "write", ms: performance.now() - started, bytes: value.length });
  };
  const wrap = <A extends unknown[]>(kind: WriteTask["kind"], run: (...args: A) => void) => (...args: A) => {
    writing = { bytes: 0 };
    const started = performance.now();
    try {
      run(...args);
    } finally {
      const bytes = writing.bytes;
      writing = null;
      if (bytes > 0 || kind === "idle") tasks.push({ kind, ms: performance.now() - started, bytes });
    }
  };
  const timer = window.setTimeout;
  const idle = window.requestIdleCallback;
  window.setTimeout = ((run: TimerHandler, ms?: number, ...rest: unknown[]) =>
    timer(typeof run === "function" ? wrap("timer", run as (...a: unknown[]) => void) : run, ms, ...rest)) as typeof window.setTimeout;
  window.requestIdleCallback = ((run: IdleRequestCallback, options?: IdleRequestOptions) => idle(wrap("idle", run), options)) as typeof window.requestIdleCallback;
  return {
    tasks,
    stop: () => {
      window.setTimeout = timer;
      window.requestIdleCallback = idle;
      prototype.setItem = setItem;
    },
  };
}

const round = (ms: number) => Math.round(ms * 100) / 100;
const summary = (tasks: readonly WriteTask[]) => {
  const of = (kind: WriteTask["kind"]) => {
    const list = tasks.filter((task) => task.kind === kind);
    return { count: list.length, maxMs: round(Math.max(0, ...list.map((task) => task.ms))), totalMs: round(list.reduce((sum, task) => sum + task.ms, 0)), maxBytes: Math.max(0, ...list.map((task) => task.bytes)) };
  };
  return { timerTasksThatWrote: of("timer"), idleTasks: of("idle"), writesOutsideTimerAndIdle: of("write") };
};

it("measures draft persistence on the typing path", async () => {
  Object.defineProperty(window, "localStorage", { configurable: true, value: realStorage });
  __resetComposerDraftStoreForTests({ clearStorage: true });
  const log = Array.from({ length: 30_000 }, (_, i) => "[build] step " + i + " compiling goat2-host-core ok").join("\n").slice(0, 1_200_000);
  setComposerDraftText("perf-log", log);
  for (let i = 0; i < 10; i += 1) setComposerDraftText("perf-small-" + i, "small draft ".repeat(85));
  let prompt = "Refactor the terminal reclaim path. ".repeat(1_400).slice(0, 48 * 1024);
  setComposerDraftText("perf-active", prompt);
  flushComposerDraftPersistence();
  // IndexedDB answers in the background; let the first spill land before measuring.
  await frames(90);

  const probe = instrumentWrites();
  try {
    for (let key = 0; key < 200; key += 1) {
      prompt += "abcdefghij"[key % 10];
      setComposerDraftText("perf-active", prompt);
      await frames(key % 50 === 49 ? 30 : 1);
    }
    await frames(120);
  } finally {
    probe.stop();
  }
  const result = summary(probe.tasks);
  console.log("P14_6_DRAFT_IO " + JSON.stringify({ ...result, storedBytes: realStorage.getItem("goat2:composer-drafts:v1")?.length ?? 0 }));
  for (const key of ["perf-log", "perf-active", ...Array.from({ length: 10 }, (_, i) => "perf-small-" + i)]) clearComposerDraft(key);
  flushComposerDraftPersistence();
  expect(result.timerTasksThatWrote.count).toBe(0);
  expect(Math.max(result.idleTasks.maxBytes, result.writesOutsideTimerAndIdle.maxBytes)).toBeLessThan(16 * 1024);
});

it("measures one IME composition update's empty check on a 3,000-line draft", () => {
  const content = Array.from({ length: 3_000 }, (_, i) => "<p>line " + i + " of a long pasted log with some text</p>").join("");
  const editor = new Editor({ extensions: [StarterKit], content });
  try {
    const doc = editor.state.doc;
    const time = (run: () => boolean) => {
      const started = performance.now();
      let hits = 0;
      for (let i = 0; i < 500; i += 1) if (run()) hits += 1;
      expect(hits).toBe(500);
      return Math.round(((performance.now() - started) / 500) * 1_000_000) / 1_000;
    };
    const textContentUs = time(() => doc.textContent.length > 0);
    const boundedUs = time(() => composerNodeHasText(doc));
    console.log("P14_6_IME_UPDATE " + JSON.stringify({ lines: doc.childCount, textBuiltPerUpdate: doc.textContent.length, textContentUsPerUpdate: textContentUs, boundedUsPerUpdate: boundedUs }));
    expect(boundedUs).toBeLessThan(textContentUs);
  } finally {
    editor.destroy();
  }
});

it("measures what a suspended terminal frees and what showing it again costs", async () => {
  const THREAD = "t-copy";
  const fake = new FakeHost(demoWorld(), { connect: "open" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  const uninstall = installTerminalHost(client);
  const box = document.createElement("div");
  box.style.cssText = "width:1100px;height:700px;display:flex;flex-direction:column";
  document.body.append(box);
  const root = createRoot(box);
  const render = (active: boolean) =>
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <PersistentThreadTerminalDrawer threadRef={threadRefOf(THREAD)} threadId={ThreadId.make(THREAD)} active={active}
          composerHeight={0} launchContext={null} keybindings={DEFAULT_RESOLVED_KEYBINDINGS}
          splitShortcutLabel={undefined} splitVerticalShortcutLabel={undefined} newShortcutLabel={undefined}
          closeShortcutLabel={undefined} onAddTerminalContext={() => {}} />
      </HostProvider>,
    );
  const subscribes = () => fake.received.filter((frame) => frame.type === "subscribe_terminal").length;
  try {
    useTerminalUiStateStore.getState().setTerminalOpen(threadRefOf(THREAD), true);
    render(true);
    await expect.poll(() => subscribes()).toBeGreaterThan(0);
    const terminalId = Object.values(useTerminalUiStateStore.getState().terminalUiStateByThreadKey)[0]?.terminalIds[0] ?? "";
    const line = "[build] compiling crate goat2-host-core v0.1.0 step 0042 ok\r\n";
    for (let i = 0; i < 4; i += 1) await client.writeTerminal(terminalId, line.repeat(Math.floor(50_000 / line.length)), { threadId: THREAD });
    await expect.poll(() => box.querySelector("canvas")?.width ?? 0).toBeGreaterThan(0);
    await frames(60);
    const canvas = box.querySelector("canvas");
    const canvasBytes = (canvas?.width ?? 0) * (canvas?.height ?? 0) * 4;
    const subscribed = subscribes();

    render(false);
    await frames(3);
    const now = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 61_000);
    window.dispatchEvent(new Event("blur"));
    await new Promise<void>((resolve) => requestIdleCallback(() => resolve()));
    now.mockRestore();
    await expect.poll(() => box.querySelectorAll("canvas").length).toBe(0);

    const tasks = longTaskRecorder();
    const started = performance.now();
    render(true);
    await expect.poll(async () => {
      await frames(1);
      return box.querySelector("canvas")?.width ?? 0;
    }).toBeGreaterThan(0);
    await frames(10);
    const restoreMs = Math.round(performance.now() - started);
    console.log("P14_6_TERMINAL " + JSON.stringify({ canvasBytesFreed: canvasBytes, restoreMs, longTasks: tasks.stop().summary, newSubscriptions: subscribes() - subscribed }));
    expect(subscribes()).toBe(subscribed);
  } finally {
    root.unmount();
    uninstall();
    client.close();
    box.remove();
  }
});
