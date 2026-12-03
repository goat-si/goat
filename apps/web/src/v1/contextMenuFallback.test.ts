// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { dismissContextMenu, showContextMenuFallback } from "./contextMenuFallback.ts";
import { remoteActionCaption, remoteActionDetail } from "../host/remoteAction.ts";
import { setWebLocaleForTest } from "../i18n";

describe("disabled context menu actions", () => {
  afterEach(() => { dismissContextMenu(); vi.restoreAllMocks(); vi.unstubAllGlobals(); setWebLocaleForTest(null); document.body.replaceChildren(); });

  it.each([
    ["en", "Not available from this machine yet. Use GOAT on Mac.", "Can't rename threads on Mac yet."],
    ["ko", "이 기기에서는 아직 사용할 수 없습니다. Mac의 GOAT에서 진행해 주세요.", "Mac의 스레드는 아직 이름을 변경할 수 없습니다."],
  ] as const)("keeps disabled actions in keyboard order and announces their explanation (%s)", async (locale, caption, explanation) => {
    setWebLocaleForTest(locale);
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { callback(0); return 1; });
    Element.prototype.scrollIntoView = vi.fn();
    const result = showContextMenuFallback([
      { id: "find", label: "Find" },
      { id: "rename", label: "Rename", disabled: true },
      { id: "copy", label: "Copy" },
    ], { x: 0, y: 0 }, "keyboard", {
      caption: remoteActionCaption({ name: "Mac" }),
      disabledExplanation: (item) => remoteActionDetail(item.id, { name: "Mac" }),
    });
    const menu = document.querySelector('[role="menu"]')!;
    const buttons = [...menu.querySelectorAll("button")];
    expect(document.activeElement).toBe(buttons[0]);
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    expect(document.activeElement).toBe(buttons[1]);
    expect(buttons[1]!.disabled).toBe(false);
    expect(buttons[1]!.getAttribute("aria-disabled")).toBe("true");
    const captionNode = document.getElementById(menu.getAttribute("aria-describedby")!);
    expect(captionNode?.textContent).toBe(caption);
    expect(menu.contains(captionNode)).toBe(false);
    for (const key of ["Enter", " "]) {
      window.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
      expect(document.querySelector('[role="status"]')?.textContent).toBe(explanation);
      expect(document.querySelector('[role="menu"]')).toBe(menu);
    }
    buttons[1]!.click();
    expect(document.querySelector('[role="status"]')?.textContent).toBe(explanation);
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    expect(document.activeElement).toBe(buttons[2]);
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(await result).toBe("copy");
  });
});
