// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_UI, type UiState } from "./uiState.ts";
import {
  dispatchDailyShortcut,
  liveDailyShortcutLookup,
  resolveFavoriteEditorTarget,
  type DispatchableKeyboardEvent,
} from "./v1ShortcutsDispatch.ts";
import type { ShortcutKeyEventLike } from "./shortcuts.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { threadKey } from "../host/threadIdentity.ts";

function makeEvent(
  key: string,
  patch: Partial<ShortcutKeyEventLike> = {},
): DispatchableKeyboardEvent & { readonly prevented: () => boolean } {
  let prevented = false;
  return {
    key,
    metaKey: false,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    ...patch,
    preventDefault() {
      prevented = true;
    },
    prevented: () => prevented,
  };
}

function makeDeps(mode: UiState["mode"], toggleSidebarActivity?: () => void) {
  return {
    state: {
      ui: { ...DEFAULT_UI, mode },
      rows: [],
      main: null,
      bot: null,
      cards: {},
      projects: [],
    },
    client: { command: vi.fn(async () => ({ ok: true as const, value: undefined })) } as never,
    setUi: vi.fn(),
    toggleSidebar: vi.fn(),
    toggleSidebarActivity,
    lookup: liveDailyShortcutLookup,
    doc: document,
    platform: "MacIntel",
    confirmDialogActive: false,
  };
}

afterEach(() => {
  localStorage.clear();
  document.body.innerHTML = "";
});

describe("dispatchDailyShortcut -> sidebar.toggleActivity", () => {
  it("dispatches Opt+Cmd+U / Ctrl+Alt+U only in Threads mode and prevents default", () => {
    const toggle = vi.fn();
    const macEvt = makeEvent("¨", { metaKey: true, altKey: true, code: "KeyU" });
    expect(dispatchDailyShortcut(macEvt, makeDeps("threads", toggle))).toBe(true);
    expect(macEvt.prevented()).toBe(true);
    expect(toggle).toHaveBeenCalledTimes(1);

    const linuxEvt = makeEvent("u", { ctrlKey: true, altKey: true, code: "KeyU" });
    expect(
      dispatchDailyShortcut(linuxEvt, {
        ...makeDeps("threads", toggle),
        platform: "Linux x86_64",
      }),
    ).toBe(true);
    expect(linuxEvt.prevented()).toBe(true);
    expect(toggle).toHaveBeenCalledTimes(2);
  });

  it("is a strict no-op outside Threads mode so Projects state never flips silently", () => {
    const toggle = vi.fn();
    for (const mode of ["bots", "settings", "fleet", "inbox", "usage"] as const) {
      const evt = makeEvent("¨", { metaKey: true, altKey: true, code: "KeyU" });
      expect(dispatchDailyShortcut(evt, makeDeps(mode, toggle))).toBe(false);
      expect(evt.prevented()).toBe(false);
    }
    expect(toggle).not.toHaveBeenCalled();
  });

  it("returns false when toggleSidebarActivity handler is absent", () => {
    const evt = makeEvent("¨", { metaKey: true, altKey: true, code: "KeyU" });
    expect(dispatchDailyShortcut(evt, makeDeps("threads", undefined))).toBe(false);
    expect(evt.prevented()).toBe(false);
  });
});

describe("open_favorite_editor target (verdict 44a)", () => {
  it("opens a local thread's folder but never a remote thread's path on this Mac", () => {
    const local = { id: "t1", projectId: null, engine: { cwd: "/Users/jun/Developer/goat" } } as never;
    const remote = { id: "t2", projectId: null, engine: { cwd: "/Users/jun/Developer/goat" }, machine: { nodeId: "studio", name: "Studio" } } as never;
    expect(resolveFavoriteEditorTarget(local, [])).toEqual({ cwd: "/Users/jun/Developer/goat" });
    expect(resolveFavoriteEditorTarget(remote, [])).toBeNull();
  });
});

it("blocks remote pin and settle shortcuts with an explanation", () => {
  const { pinnedAt: _pinnedAt, ...base } = Object.values(demoWorld().threads)[0]!.card;
  const card = { ...base, id: "remote", machine: { nodeId: "peer", name: "Mac Studio" }, kind: "user" as const, archivedAt: null, settledOverride: "active" as const };
  const deps = makeDeps("threads");
  const command = vi.fn();
  const notifyError = vi.fn();
  for (const [key, label] of [["p", "Pin thread"], ["s", "Mark done"]]) {
    const event = makeEvent(key!, { metaKey: true, shiftKey: true });
    expect(dispatchDailyShortcut(event, { ...deps, client: { command } as never, state: { ...deps.state, ui: { ...deps.state.ui, threadId: card.id }, cards: { [card.id]: card } }, notifyError })).toBe(true);
    expect(event.prevented()).toBe(true);
    expect(notifyError).toHaveBeenCalledWith(`${label} on Mac Studio isn't available yet · Local threads only for now`);
  }
  expect(command).not.toHaveBeenCalled();
});

it("with a host that forwards thread commands, remote pin and settle shortcuts name the remote thread by its machine", async () => {
  const { pinnedAt: _pinnedAt, ...base } = Object.values(demoWorld().threads)[0]!.card;
  const machine = { nodeId: "peer", name: "Mac Studio" };
  const card = { ...base, id: "same-id", machine, kind: "user" as const, archivedAt: null, settledOverride: "active" as const };
  const deps = makeDeps("threads");
  const command = vi.fn(async () => ({ ok: true }));
  const notifyError = vi.fn();
  for (const key of ["p", "s"]) {
    const event = makeEvent(key, { metaKey: true, shiftKey: true });
    expect(dispatchDailyShortcut(event, { ...deps, client: { command, remoteThreadCommands: () => true } as never, state: { ...deps.state, ui: { ...deps.state.ui, threadId: card.id }, cards: { [card.id]: card } }, notifyError })).toBe(true);
  }
  expect(notifyError).not.toHaveBeenCalled();
  expect(command.mock.calls.map((c) => (c as unknown[])[0])).toEqual([
    expect.objectContaining({ type: "pin_thread", threadId: threadKey("same-id", machine) }),
    expect.objectContaining({ type: "settle_thread", threadId: threadKey("same-id", machine) }),
  ]);
});
