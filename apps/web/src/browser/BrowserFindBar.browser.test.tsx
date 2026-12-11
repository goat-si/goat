// Real Chromium browser test for BrowserFindBar IME Escape guard (PR-023) in Light and Dark themes.
import "../app.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { V1Boundary } from "../V1Boundary";
import { BrowserFindBar } from "./BrowserFindBar";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

for (const theme of ["light", "dark"] as const) {
  it(`${theme}: keeps BrowserFindBar open during CJK IME Escape`, async () => {
    await page.viewport(560, 140);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    const host = document.createElement("div");
    host.style.cssText =
      "position:relative;width:520px;height:88px;padding:16px;background:var(--goat2-canvas)";
    document.body.append(host);
    const root = createRoot(host);
    const onClose = vi.fn();
    try {
      await act(async () =>
        root.render(
          <V1Boundary>
            <BrowserFindBar runtimeTabId="tab-browser-1" open={true} focusNonce={1} onClose={onClose} />
          </V1Boundary>,
        ),
      );
      const input = host.querySelector<HTMLInputElement>("[data-browser-find-input]");
      expect(input).not.toBeNull();
      const webkitEscape = new KeyboardEvent("keydown", {
        key: "Escape",
        isComposing: false,
        bubbles: true,
        cancelable: true,
      });
      Object.defineProperty(webkitEscape, "keyCode", { value: 229 });
      await act(async () => {
        input!.dispatchEvent(webkitEscape);
      });
      expect(onClose).not.toHaveBeenCalled();
      await page.screenshot({
        element: host,
        path: "../../../../.vitest/browser-find-bar-" + theme + ".png",
      });
    } finally {
      act(() => root.unmount());
      host.remove();
    }
  });
}
