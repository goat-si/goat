// @vitest-environment jsdom
// P6-K: Cmd+Shift+Enter (thread.steerQueuedMessage, GOAT 1 ChatView.tsx:2812 steerNext @ 916b5ccc1b2) steers the
// first queued message of the running thread from the real queued-messages strip.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { QueuedInput } from "@goat2/contracts-rs";
import { DEFAULT_UI } from "../../../../ui-state/uiState.ts";
import { dispatchDailyShortcut, liveDailyShortcutLookup } from "../../../../ui-state/v1ShortcutsDispatch.ts";
import { ComposerQueuedMessages, type QueuedCommandResult } from "./ComposerQueuedMessages.tsx";

const queued: QueuedInput[] = [
  { inputId: "u1", text: "first follow-up", mode: "followup", source: { kind: "user" } },
  { inputId: "u2", text: "second follow-up", mode: "followup", source: { kind: "user" } },
];

afterEach(() => {
  document.body.innerHTML = "";
});

function pressSteer() {
  let prevented = false;
  const handled = dispatchDailyShortcut(
    { key: "Enter", code: "Enter", metaKey: true, ctrlKey: false, altKey: false, shiftKey: true, preventDefault: () => { prevented = true; } },
    {
      state: { ui: { ...DEFAULT_UI, mode: "threads", threadId: "t-1" }, rows: [], main: null, bot: null, cards: {}, projects: [] },
      client: { command: vi.fn() } as never,
      setUi: vi.fn(),
      toggleSidebar: vi.fn(),
      lookup: liveDailyShortcutLookup,
      doc: document,
      platform: "MacIntel",
      confirmDialogActive: false,
    },
  );
  return { handled, prevented };
}

function renderStrip(running: boolean, threadId = "t-1", canPromoteToSteer?: boolean) {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const run = vi.fn(async () => ({ ok: true }) as unknown as QueuedCommandResult);
  const container = document.createElement("div");
  container.setAttribute("data-slot", "composer-shell");
  document.body.append(container);
  const root = createRoot(container);
  act(() => {
    root.render(createElement(ComposerQueuedMessages, { queued, threadId, running, canPromoteToSteer, run, edit: () => {} }));
  });
  return { run, unmount: () => act(() => root.unmount()) };
}

it.each([false, true, undefined])("reflects host steering availability %s", (allowed) => {
  const { unmount } = renderStrip(true, "t-1", allowed);
  const buttons = document.querySelectorAll('[data-queued-steer]');
  expect(buttons.length > 0).toBe(allowed !== false);
  unmount();
});

it("steers the first queued message of a running thread", async () => {
  const { run, unmount } = renderStrip(true);
  let result: ReturnType<typeof pressSteer> | undefined;
  await act(async () => { result = pressSteer(); });
  expect(result).toEqual({ handled: true, prevented: true });
  expect(run).toHaveBeenCalledTimes(1);
  expect(run).toHaveBeenCalledWith(expect.objectContaining({ type: "promote_to_steer", threadId: "t-1", inputId: "u1" }));
  unmount();
});

it("leaves another running thread's queue alone (a side chat or second pane)", async () => {
  const { run, unmount } = renderStrip(true, "t-side");
  let result: ReturnType<typeof pressSteer> | undefined;
  await act(async () => { result = pressSteer(); });
  expect(result).toEqual({ handled: false, prevented: false });
  expect(run).not.toHaveBeenCalled();
  unmount();
});

it("does nothing while the thread is not running (its button sends instead of steering)", async () => {
  const { run, unmount } = renderStrip(false);
  let result: ReturnType<typeof pressSteer> | undefined;
  await act(async () => { result = pressSteer(); });
  expect(result).toEqual({ handled: false, prevented: false });
  expect(run).not.toHaveBeenCalled();
  unmount();
});

