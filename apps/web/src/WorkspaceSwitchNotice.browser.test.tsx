import "./app.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { loadWebLocale, setWebLocaleForTest, webT } from "./i18n/index";
import { installPalettePort, type PaletteHostPort } from "./palette/palettePort";
import { WorkspaceSwitchNotice } from "./threads/thread-mode/WorkspaceSwitchNotice";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

for (const locale of ["en", "ko"] as const) {
  it(`keeps the refusal and draft action visible in ${locale}`, async () => {
    setWebLocaleForTest(locale);
    await loadWebLocale(locale);
    const host = document.createElement("div");
    host.style.cssText = "padding:16px;background:var(--background);color:var(--foreground)";
    document.body.append(host);
    const root = createRoot(host);
    const openNewThread = vi.fn();
    installPalettePort({ openNewThread } as unknown as PaletteHostPort);
    try {
      for (const reason of ["blocked", "consent"] as const) {
        const width = reason === "blocked" ? 580 : 320;
        await page.viewport(width, 280);
        await act(async () => root.render(<WorkspaceSwitchNotice reason={reason} />));
        expect(host.querySelector("button")?.textContent).toBe(webT("ux.sidebar.newChat"));
        expect(host.scrollWidth).toBeLessThanOrEqual(width);
        const action = host.querySelector("button")!.getBoundingClientRect();
        expect(action.right).toBeLessThanOrEqual(width);
        expect(action.height).toBeGreaterThanOrEqual(24);
        const text = host.querySelector("span")!.getBoundingClientRect();
        expect(action.left >= text.right + 6 || action.top >= text.bottom + 6).toBe(true);
        expect(openNewThread).not.toHaveBeenCalled();
        await page.screenshot({ element: host, path: `../../../.vitest/switch-${reason}-${locale}.png` });
      }
    } finally {
      act(() => root.unmount());
      host.remove();
      installPalettePort(null);
      setWebLocaleForTest(null);
    }
  });
}
