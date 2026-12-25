// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_UI, type UiState } from "./uiState.ts";
import {
  dispatchDailyShortcut,
  liveDailyShortcutLookup,
  resolveFavoriteEditorTarget,
  dispatchForwardedCommand,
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

describe("dispatchDailyShortcut -> sidebar.toggleSections (#7001)", () => {
  const press = (patch: Partial<ShortcutKeyEventLike> = {}) => makeEvent("©", { metaKey: true, altKey: true, code: "KeyG", ...patch });
  function mountButton(wrapper = "") {
    document.body.innerHTML = "<div " + wrapper + "><button data-top-toggle-all='collapse'></button></div>";
    const clicked = vi.fn();
    document.querySelector("button")!.addEventListener("click", clicked);
    return clicked;
  }

  it("presses the sections header's button on Opt+Cmd+G / Ctrl+Alt+G and from a focused web page", () => {
    const clicked = mountButton();
    const mac = press();
    expect(dispatchDailyShortcut(mac, makeDeps("threads"))).toBe(true);
    expect(mac.prevented()).toBe(true);
    const linux = makeEvent("g", { ctrlKey: true, altKey: true, code: "KeyG" });
    expect(dispatchDailyShortcut(linux, { ...makeDeps("threads"), platform: "Linux x86_64" })).toBe(true);
    expect(dispatchForwardedCommand("sidebar.toggleSections", makeDeps("threads"))).toBe(true);
    expect(clicked).toHaveBeenCalledTimes(3);
  });

  it("leaves the key alone when the sections are not on screen, on repeat and behind a dialog", () => {
    const absent = press();
    expect(dispatchDailyShortcut(absent, makeDeps("threads"))).toBe(false);
    expect(absent.prevented()).toBe(false);
    for (const wrapper of ["inert", "hidden"]) {
      const clicked = mountButton(wrapper);
      expect(dispatchDailyShortcut(press(), makeDeps("threads")), wrapper).toBe(false);
      expect(clicked).not.toHaveBeenCalled();
    }
    const clicked = mountButton();
    expect(dispatchDailyShortcut(press({ repeat: true }), makeDeps("threads"))).toBe(false);
    // A custom key without a when clause still stays with a focused terminal.
    const bound = { ...makeDeps("threads"), lookup: { resolveCommand: () => "sidebar.toggleSections" } };
    document.body.insertAdjacentHTML("beforeend", '<div class="xterm"><textarea></textarea></div>');
    const target = document.querySelector("textarea")!;
    target.focus();
    expect(dispatchDailyShortcut(press({ target }), bound)).toBe(false);
    target.blur();
    document.body.insertAdjacentHTML("beforeend", '<div role="dialog"></div>');
    expect(dispatchDailyShortcut(press(), makeDeps("threads"))).toBe(false);
    expect(clicked).not.toHaveBeenCalled();
  });
});

describe("dispatchDailyShortcut -> artifacts.open", () => {
  it("Opt+Cmd+L / Ctrl+Alt+L opens the Artifacts Studio from anywhere outside a terminal or overlay", () => {
    const mac = makeDeps("threads");
    const macEvt = makeEvent("¬", { metaKey: true, altKey: true, code: "KeyL" });
    expect(dispatchDailyShortcut(macEvt, mac)).toBe(true);
    expect(macEvt.prevented()).toBe(true);
    expect(mac.setUi).toHaveBeenCalledWith({ mode: "artifacts" });

    const linux = { ...makeDeps("bots"), platform: "Linux x86_64" };
    const linuxEvt = makeEvent("l", { ctrlKey: true, altKey: true, code: "KeyL" });
    expect(dispatchDailyShortcut(linuxEvt, linux)).toBe(true);
    expect(linux.setUi).toHaveBeenCalledWith({ mode: "artifacts" });
  });

  it("leaves Cmd+Shift+A to the composer mode menu", () => {
    const deps = makeDeps("threads");
    const evt = makeEvent("a", { metaKey: true, shiftKey: true, code: "KeyA" });
    dispatchDailyShortcut(evt, deps);
    expect(deps.setUi).not.toHaveBeenCalledWith({ mode: "artifacts" });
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
    expect(notifyError).toHaveBeenCalledWith(`${label} on Mac Studio needs a newer GOAT 2 on this machine`);
  }
  expect(command).not.toHaveBeenCalled();
});

it("says a remote shortcut waits for host status, not for a newer GOAT 2, before this host has reported its flags", () => {
  const { pinnedAt: _pinnedAt, ...base } = Object.values(demoWorld().threads)[0]!.card;
  const card = { ...base, id: "remote", machine: { nodeId: "peer", name: "Mac Studio" }, kind: "user" as const, archivedAt: null, settledOverride: "active" as const };
  const deps = makeDeps("threads");
  const command = vi.fn();
  const notifyError = vi.fn();
  const client = { command, remoteThreadCommands: () => null } as never;
  for (const [key, label] of [["p", "Pin thread"], ["s", "Mark done"]]) {
    const event = makeEvent(key!, { metaKey: true, shiftKey: true });
    expect(dispatchDailyShortcut(event, { ...deps, client, state: { ...deps.state, ui: { ...deps.state.ui, threadId: card.id }, cards: { [card.id]: card } }, notifyError })).toBe(true);
    expect(notifyError).toHaveBeenCalledWith(`${label} on Mac Studio waits for GOAT 2 on this machine to report what it forwards`);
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

describe("dispatchDailyShortcut -> composer controls and queue steer (GOAT 1 composerShortcuts / steerNext)", () => {
  function composer(html: string): HTMLElement {
    const shell = document.createElement("div");
    shell.setAttribute("data-slot", "composer-shell");
    shell.innerHTML = html;
    document.body.appendChild(shell);
    return shell;
  }

  it("Cmd+Shift+A opens the runtime mode menu of the bot chat the person is in", () => {
    const shell = composer('<div data-composer-variant="bot"><textarea></textarea><button data-composer-shortcut="composer.mode">Mode</button></div>');
    const trigger = shell.querySelector<HTMLButtonElement>('[data-composer-shortcut="composer.mode"]')!;
    const click = vi.fn();
    trigger.addEventListener("click", click);
    shell.querySelector("textarea")!.focus();
    const evt = makeEvent("a", { metaKey: true, shiftKey: true, code: "KeyA" });
    expect(dispatchDailyShortcut(evt, makeDeps("bots"))).toBe(true);
    expect(evt.prevented()).toBe(true);
    expect(click).toHaveBeenCalledTimes(1);
  });

  it("Cmd+Shift+E opens the reasoning control of the composer the person is in", () => {
    const other = composer('<button data-composer-shortcut="composer.effort">Other</button>');
    const mine = composer('<textarea></textarea><button data-composer-shortcut="composer.effort">Reasoning</button>');
    const otherClick = vi.fn();
    const mineClick = vi.fn();
    other.querySelector("button")!.addEventListener("click", otherClick);
    mine.querySelector("button")!.addEventListener("click", mineClick);
    mine.querySelector("textarea")!.focus();
    const evt = makeEvent("e", { metaKey: true, shiftKey: true, code: "KeyE" });
    expect(dispatchDailyShortcut(evt, makeDeps("threads"))).toBe(true);
    expect(evt.prevented()).toBe(true);
    expect(mineClick).toHaveBeenCalledTimes(1);
    expect(otherClick).not.toHaveBeenCalled();
  });

  it("Cmd+Shift+H and Cmd+Shift+X open the machine and workspace control; a disabled control is left alone", () => {
    const shell = composer('<button data-composer-shortcut="composer.host composer.workspace">Run context</button><button data-composer-shortcut="composer.mode" disabled>Mode</button>');
    const click = vi.fn();
    shell.querySelector("button")!.addEventListener("click", click);
    expect(dispatchDailyShortcut(makeEvent("h", { metaKey: true, shiftKey: true, code: "KeyH" }), makeDeps("threads"))).toBe(true);
    expect(dispatchDailyShortcut(makeEvent("x", { metaKey: true, shiftKey: true, code: "KeyX" }), makeDeps("threads"))).toBe(true);
    expect(click).toHaveBeenCalledTimes(2);
    const mode = makeEvent("a", { metaKey: true, shiftKey: true, code: "KeyA" });
    expect(dispatchDailyShortcut(mode, makeDeps("threads"))).toBe(false);
    expect(mode.prevented()).toBe(false);
  });

  it("Cmd+Shift+Enter steers the active thread's first queued message, never another thread's", () => {
    const deps = () => {
      const base = makeDeps("threads");
      return { ...base, state: { ...base.state, ui: { ...base.state.ui, threadId: "t-1" } } };
    };
    const shell = composer('<button data-queued-steer="t-other">Steer</button>');
    const otherClick = vi.fn();
    shell.querySelector("button")!.addEventListener("click", otherClick);
    // Only another thread (a side chat, a second pane) has a queue: nothing happens.
    const none = makeEvent("Enter", { metaKey: true, shiftKey: true, code: "Enter" });
    expect(dispatchDailyShortcut(none, deps())).toBe(false);
    expect(none.prevented()).toBe(false);
    expect(otherClick).not.toHaveBeenCalled();

    const mine = composer('<button data-queued-steer="t-1">Steer</button><button data-queued-steer="t-1">Steer</button>');
    const [first, second] = Array.from(mine.querySelectorAll("button"));
    const firstClick = vi.fn();
    const secondClick = vi.fn();
    first!.addEventListener("click", firstClick);
    second!.addEventListener("click", secondClick);
    const evt = makeEvent("Enter", { metaKey: true, shiftKey: true, code: "Enter" });
    expect(dispatchDailyShortcut(evt, deps())).toBe(true);
    expect(firstClick).toHaveBeenCalledTimes(1);
    expect(secondClick).not.toHaveBeenCalled();
    expect(otherClick).not.toHaveBeenCalled();
  });
});

describe("dispatchForwardedCommand with an external job open", () => {
  it("acts on the job's own panel, never on New chat's, and leaves the thread-only tabs alone", () => {
    const deps = {
      ...makeDeps("threads"), toggleRightPanel: vi.fn(), toggleDiffPanel: vi.fn(), toggleBrowser: vi.fn(() => true), closeRightPanelTab: vi.fn(() => true),
    };
    deps.state.ui = { ...deps.state.ui, threadId: null, externalJobId: "j1" };
    for (const command of ["rightPanel.toggle", "diff.toggle", "preview.toggle", "rightPanel.close"]) dispatchForwardedCommand(command, deps);
    expect(deps.toggleRightPanel).toHaveBeenCalledWith("external-job:j1");
    expect(deps.closeRightPanelTab).toHaveBeenCalledWith("external-job:j1");
    expect(deps.toggleDiffPanel).not.toHaveBeenCalled();
    expect(deps.toggleBrowser).not.toHaveBeenCalled();
  });
});
