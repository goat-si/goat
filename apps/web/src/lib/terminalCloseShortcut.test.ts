import { describe, expect, it } from "vitest";

import type { ResolvedKeybindingsConfig } from "@goat2/contracts";

import { preventTerminalCloseShortcut, type TerminalCloseShortcutEvent } from "./terminalCloseShortcut";

const keybindings = [
  {
    command: "terminal.close",
    shortcut: {
      key: "w",
      metaKey: false,
      ctrlKey: false,
      shiftKey: false,
      altKey: false,
      modKey: true,
    },
    whenAst: { type: "identifier", name: "terminalFocus" },
  },
] satisfies ResolvedKeybindingsConfig;

type KeyboardEventOverrides = Partial<
  Pick<
    TerminalCloseShortcutEvent,
    "key" | "code" | "metaKey" | "ctrlKey" | "shiftKey" | "altKey" | "repeat"
  >
>;

function keyboardEvent(
  overrides: KeyboardEventOverrides = {},
): TerminalCloseShortcutEvent & { readonly defaultPrevented: boolean } {
  let defaultPrevented = false;
  return {
    key: "w",
    code: "KeyW",
    metaKey: false,
    ctrlKey: true,
    shiftKey: false,
    altKey: false,
    repeat: false,
    ...overrides,
    preventDefault: () => {
      defaultPrevented = true;
    },
    get defaultPrevented() {
      return defaultPrevented;
    },
  };
}

describe("terminal close shortcut guards", () => {
  it("claims the terminal close shortcut and leaves other keys alone", () => {
    const firstPress = keyboardEvent();
    expect(preventTerminalCloseShortcut(firstPress, keybindings, "Linux x86_64")).toBe(true);
    expect(firstPress.defaultPrevented).toBe(true);

    const unrelated = keyboardEvent({ key: "q", code: "KeyQ" });
    expect(preventTerminalCloseShortcut(unrelated, keybindings, "Linux x86_64")).toBe(false);
    expect(unrelated.defaultPrevented).toBe(false);
  });
});
