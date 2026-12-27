// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import { __setClientSettingsForTests } from "./hooks/useSettings.ts";
import { KeyboardShortcutsDialog } from "./KeyboardShortcutsDialog.tsx";
import { RailAccountMenu } from "./RailAccountMenu.tsx";
import { V1I18n } from "./i18n.tsx";
import {
  __resetKeybindingsForTests,
  upsertLocalKeybindingRule,
} from "./keybindingsStore.ts";
import { closeShortcutsHelp, openShortcutsHelp } from "./shortcutsHelpStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
let disposeClientSettings: Disposable | null = null;

function setNativeInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

async function flushUi(ticks = 4) {
  for (let i = 0; i < ticks; i += 1) {
    await act(async () => {
      await new Promise<void>((resolve) => queueMicrotask(resolve));
    });
  }
}

beforeEach(() => {
  localStorage.clear();
  __resetKeybindingsForTests();
  closeShortcutsHelp();
  disposeClientSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS });
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
    Element.prototype.getAnimations = () => [];
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  disposeClientSettings?.[Symbol.dispose]();
  disposeClientSettings = null;
  __resetKeybindingsForTests();
  closeShortcutsHelp();
  localStorage.clear();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

async function renderDialog(opts: {
  readonly open?: boolean;
  readonly onOpenSettings?: () => void;
  readonly platform?: string;
} = {}) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const onOpenSettings = opts.onOpenSettings ?? vi.fn();
  act(() => {
    root.render(
      createElement(
        V1I18n,
        null,
        createElement(KeyboardShortcutsDialog, {
          open: opts.open ?? true,
          onOpenSettings,
          platform: opts.platform ?? "MacIntel",
        }),
      ),
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  await flushUi();
  return {
    container,
    onOpenSettings,
    rerender: async (nextOpen: boolean) => {
      act(() => {
        root.render(
          createElement(
            V1I18n,
            null,
            createElement(KeyboardShortcutsDialog, {
              open: nextOpen,
              onOpenSettings,
              platform: opts.platform ?? "MacIntel",
            }),
          ),
        );
      });
      await flushUi();
    },
  };
}

describe("KeyboardShortcutsDialog", () => {
  it("lists every active binding plus built-in shortcuts, hides unassigned rows, and reflects custom rebinds", async () => {
    upsertLocalKeybindingRule({
      command: "settings.open",
      key: "mod+alt+,",
      when: "!terminalFocus",
      replace: { command: "settings.open", key: "mod+,", when: "!terminalFocus" },
    });
    upsertLocalKeybindingRule({
      command: "usage.open",
      key: "mod+u",
      when: "false",
      replace: { command: "usage.open", key: "mod+u", when: "!terminalFocus" },
    });

    await renderDialog({ open: true, platform: "MacIntel" });

    const popup = document.querySelector<HTMLElement>("[data-shortcuts-cheatsheet]");
    expect(popup).not.toBeNull();
    expect(popup?.querySelector('[data-cheatsheet-command="settings.open"]')).not.toBeNull();
    expect(popup?.querySelector('[data-cheatsheet-command="shortcuts.help"]')).not.toBeNull();
    expect(popup?.querySelector('[data-cheatsheet-command="navigation.back"]')).not.toBeNull();
    expect(popup?.querySelector('[data-cheatsheet-command="navigation.forward"]')).not.toBeNull();
    expect(popup?.querySelector('[data-cheatsheet-command="chat.find"]')).not.toBeNull();
    expect(popup?.querySelector('[data-cheatsheet-command="projectSearch.toggle"]')).not.toBeNull();
    // Unassigned binding is omitted from active cheatsheet.
    expect(popup?.querySelector('[data-cheatsheet-command="usage.open"]')).toBeNull();
    // Built-in & Desktop section is rendered.
    expect(popup?.querySelector('[data-cheatsheet-builtin="builtin.stopTurn"]')).not.toBeNull();
    expect(popup?.querySelector('[data-cheatsheet-builtin="builtin.zoomIn"]')).not.toBeNull();
    expect(popup?.querySelector('[data-cheatsheet-builtin="builtin.panelZoom"]')?.textContent).toContain("Zoom the focused browser or artifact tab");
    // Cmd+Shift+R hard-reloads the Browser panel's page while the panel has focus, and force-reloads the app elsewhere.
    expect(popup?.querySelector('[data-cheatsheet-builtin="builtin.browserHardReload"]')?.textContent).toContain(
      "Hard reload browser page",
    );
    expect(popup?.querySelector('[data-cheatsheet-builtin="builtin.forceReload"]')).not.toBeNull();
  });

  it("filters shortcuts without carrying data-keybinding-capture and opens Settings › Shortcuts from the footer CTA", async () => {
    openShortcutsHelp();
    const onOpenSettings = vi.fn();
    const { rerender } = await renderDialog({ open: true, onOpenSettings, platform: "MacIntel" });

    const search = document.querySelector<HTMLInputElement>('[data-shortcuts-cheatsheet] input[role="searchbox"]');
    expect(search).not.toBeNull();
    expect(search?.hasAttribute("data-keybinding-capture")).toBe(false);

    act(() => {
      setNativeInputValue(search!, "Settings: Open");
    });
    await flushUi();
    expect(document.querySelector('[data-cheatsheet-command="settings.open"]')).not.toBeNull();
    expect(document.querySelector('[data-cheatsheet-command="diff.toggle"]')).toBeNull();

    // Closing via controlled open=false (e.g. Mod+Shift+/ toggle) clears the filter on reopen.
    await rerender(false);
    await rerender(true);
    const reopenedSearch = document.querySelector<HTMLInputElement>(
      '[data-shortcuts-cheatsheet] input[role="searchbox"]',
    );
    expect(reopenedSearch?.value).toBe("");
    act(() => {
      setNativeInputValue(reopenedSearch!, "Settings: Open");
    });
    await flushUi();

    // Escape clears search first while keeping dialog mounted.
    act(() => {
      reopenedSearch!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    await flushUi();
    expect(reopenedSearch?.value).toBe("");

    const customizeBtn = document.querySelector<HTMLButtonElement>("[data-cheatsheet-customize]");
    expect(customizeBtn).not.toBeNull();
    act(() => {
      customizeBtn!.click();
    });
    await flushUi();
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
  });

  it("updates RailAccountMenu Settings shortcut badge live and hides it when settings.open is unassigned", async () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(
          V1I18n,
          null,
          createElement(RailAccountMenu, {
            active: false,
            platform: "MacIntel",
            onOpen: vi.fn(),
          } as unknown as Parameters<typeof RailAccountMenu>[0]),
        ),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };
    await flushUi();

    const trigger = container.querySelector<HTMLButtonElement>("button")!;
    act(() => {
      trigger.click();
    });
    await flushUi();

    const settingsItem = () =>
      document.body.querySelector<HTMLElement>('[data-rail-account-action="settings"]');
    expect(settingsItem()?.querySelector('[data-slot="menu-shortcut"]')?.textContent).toBe("⌘,");

    // Rebind settings.open -> badge updates live.
    act(() => {
      upsertLocalKeybindingRule({
        command: "settings.open",
        key: "mod+alt+,",
        when: "!terminalFocus",
        replace: { command: "settings.open", key: "mod+,", when: "!terminalFocus" },
      });
    });
    await flushUi();
    expect(settingsItem()?.querySelector('[data-slot="menu-shortcut"]')?.textContent).toBe("⌥⌘,");

    // Unassign settings.open -> badge disappears and aria-keyshortcuts is omitted.
    act(() => {
      upsertLocalKeybindingRule({
        command: "settings.open",
        key: "mod+,",
        when: "false",
        replace: { command: "settings.open", key: "mod+alt+,", when: "!terminalFocus" },
      });
    });
    await flushUi();
    expect(settingsItem()?.querySelector('[data-slot="menu-shortcut"]')).toBeNull();
    expect(settingsItem()?.getAttribute("aria-keyshortcuts")).toBeNull();
  });

  it("ignores IME composition Escape in the shortcuts searchbox without clearing query or closing dialog (PR-028)", async () => {
    const onOpenChange = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(
          V1I18n,
          null,
          createElement(KeyboardShortcutsDialog, {
            open: true,
            onOpenChange,
            onOpenSettings: vi.fn(),
            platform: "MacIntel",
          }),
        ),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };
    await flushUi();

    const search = document.body.querySelector<HTMLInputElement>('input[role="searchbox"]');
    expect(search).not.toBeNull();
    act(() => {
      setNativeInputValue(search!, "한글");
    });
    await flushUi();
    expect(search!.value).toBe("한글");

    // Active IME composition Escape (isComposing=true) must neither wipe query nor close the dialog.
    act(() => {
      search!.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", isComposing: true, bubbles: true, cancelable: true }),
      );
    });
    await flushUi();
    expect(search!.value).toBe("한글");
    expect(onOpenChange).not.toHaveBeenCalledWith(false);

    // WebKit/macOS IME cancel Escape (isComposing=false, keyCode=229) must also preserve query and dialog.
    const webkitEscape = new KeyboardEvent("keydown", {
      key: "Escape",
      isComposing: false,
      bubbles: true,
      cancelable: true,
    });
    Object.defineProperty(webkitEscape, "keyCode", { value: 229 });
    act(() => {
      search!.dispatchEvent(webkitEscape);
    });
    await flushUi();
    expect(search!.value).toBe("한글");
    expect(onOpenChange).not.toHaveBeenCalledWith(false);

    // Plain Escape clears the search query without closing the dialog.
    act(() => {
      search!.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", isComposing: false, bubbles: true, cancelable: true }),
      );
    });
    await flushUi();
    expect(search!.value).toBe("");
    expect(onOpenChange).not.toHaveBeenCalledWith(false);
  });
});
