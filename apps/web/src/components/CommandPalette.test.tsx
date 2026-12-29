// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CommandPalette } from "./CommandPalette.tsx";
import { setGoat2Location, setGoat2Navigator } from "../npm-shims/tanstack-react-router.tsx";
import { __resetKeybindingsForTests } from "../keybindingsStore.ts";
import { V1I18n } from "../surfaces.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;

beforeEach(() => {
  __resetKeybindingsForTests();
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  setGoat2Navigator(() => {});
  setGoat2Location({ pathname: "/", hash: "", search: {}, state: {} });
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  vi.restoreAllMocks();
});

function renderPalette(children: ReactNode = <div data-app-body="" />) {
  act(() => {
    root.render(
      <V1I18n>
        <CommandPalette>{children}</CommandPalette>
      </V1I18n>,
    );
  });
}

describe("CommandPalette shortcuts (#10)", () => {
  it("does not hijack Cmd+U (usage.open) when Usage is open so v1ShortcutsDispatch toggles Usage off cleanly", () => {
    const navigated: string[] = [];
    setGoat2Location({ pathname: "/usage", hash: "", search: {}, state: {} });
    setGoat2Navigator((opts) => {
      if (opts.to) navigated.push(opts.to);
    });
    renderPalette();

    const event = new KeyboardEvent("keydown", {
      key: "u",
      code: "KeyU",
      metaKey: true,
      bubbles: true,
      cancelable: true,
    });
    act(() => {
      window.dispatchEvent(event);
    });

    expect(event.defaultPrevented).toBe(false);
    expect(navigated).toEqual([]);
  });

  it("toggles CommandPalette when desktop forwards commandPalette.toggle via onMenuAction", () => {
    let menuListener: ((action: string) => void) | null = null;
    (window as { goat2Desktop?: unknown }).goat2Desktop = {
      onMenuAction: (listener: (action: string) => void) => {
        menuListener = listener;
        return () => {
          menuListener = null;
        };
      },
    };
    renderPalette();
    expect(menuListener).not.toBeNull();
    expect(document.querySelector('[data-slot="command-dialog-popup"]')).toBeNull();

    act(() => {
      menuListener?.("commandPalette.toggle");
    });
    expect(document.querySelector('[data-slot="command-dialog-popup"]')).not.toBeNull();

    act(() => {
      menuListener?.("commandPalette.toggle");
    });
    expect(document.querySelector('[data-slot="command-dialog-popup"]')).toBeNull();
  });
});
