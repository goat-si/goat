// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { STICKY_MODIFIERS_OFF, type StickyModifiers } from "@goat2/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", async () => {
  const doubles = await import("./lensTestDoubles.test-support");
  return { Platform: { OS: "ios" }, View: doubles.View, ScrollView: doubles.ScrollView, Pressable: doubles.Pressable };
});
vi.mock("../../../components/ui/AppText", async () => ({ AppText: (await import("./lensTestDoubles.test-support")).Text }));
vi.mock("../../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../../i18n/safeGT", async () => {
  const { gtStub } = await import("./lensTestDoubles.test-support");
  return { useSafeGT: () => gtStub };
});

import { SPECIAL_KEY_BAR_HEIGHT, TerminalSpecialKeyBar } from "./TerminalSpecialKeyBar";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const theme = { background: "#000", foreground: "#fff", border: "#333" } as never;
const roots: Array<ReturnType<typeof createRoot>> = [];
afterEach(async () => {
  for (const root of roots.splice(0)) await act(() => root.unmount());
});

async function render(modifiers: StickyModifiers, onKey = vi.fn()) {
  const container = document.createElement("div");
  const root = createRoot(container);
  roots.push(root);
  await act(() =>
    root.render(
      <TerminalSpecialKeyBar
        modifiers={modifiers}
        theme={theme}
        keyboardVisible={false}
        canAttachOutput
        onKey={onKey}
        onToggleKeyboard={() => {}}
      />,
    ),
  );
  return { container, onKey };
}

describe("TerminalSpecialKeyBar", () => {
  it("is 52pt on iOS and lists the 8 fixed keys first, then the extras", async () => {
    expect(SPECIAL_KEY_BAR_HEIGHT).toBe(52);
    const { container } = await render(STICKY_MODIFIERS_OFF);
    const ids = [...container.querySelectorAll("[data-testid^=terminal-key-]")].map((el) => el.getAttribute("data-testid"));
    expect(ids).toEqual([
      "terminal-key-esc", "terminal-key-tab", "terminal-key-ctrl", "terminal-key-up", "terminal-key-down",
      "terminal-key-left", "terminal-key-right", "terminal-key-ctrl-c",
      "terminal-key-alt", "terminal-key-paste", "terminal-key-clear", "terminal-key-attach-output",
      "terminal-key-keyboard",
    ]);
  });

  it("Ctrl and Alt are toggle buttons whose checked state shows off, one-shot (mixed) and locked", async () => {
    const { container } = await render({ ...STICKY_MODIFIERS_OFF, ctrl: "one-shot", alt: "locked" });
    const ctrl = container.querySelector("[data-testid=terminal-key-ctrl]");
    const alt = container.querySelector("[data-testid=terminal-key-alt]");
    expect(ctrl?.getAttribute("role")).toBe("togglebutton");
    expect(ctrl?.getAttribute("aria-checked")).toBe("mixed");
    expect(alt?.getAttribute("aria-checked")).toBe("true");
    expect(container.querySelector("[data-testid=terminal-key-esc]")?.getAttribute("role")).toBe("button");
  });

  it("reports the pressed key", async () => {
    const { container, onKey } = await render(STICKY_MODIFIERS_OFF);
    await act(() => (container.querySelector("[data-testid=terminal-key-ctrl-c]") as HTMLButtonElement).click());
    expect(onKey).toHaveBeenCalledWith("ctrl-c");
  });
});
