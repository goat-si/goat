import "./app.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { setWebLocaleForTest } from "./i18n/index.ts";
import { MemoryDreamReviewCard } from "./settings/memory/MemoryDreamReviewCard.tsx";
import { ContextUsageRing } from "./threads/ContextUsageRing.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

for (const theme of ["light", "dark"]) {
  it(theme + " memory review and on-demand session details", async () => {
    await page.viewport(800, 600);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    setWebLocaleForTest("en");
    const host = document.createElement("div");
    host.style.cssText = "width:720px;padding:24px;background:var(--surface-shell);box-sizing:border-box";
    document.body.append(host);
    const root = createRoot(host);
    const resolve = vi.fn(async () => true);
    const proposal = { runId: "review", at: "2026-12-14T01:30:00Z", baseSha256: "abc",
      proposedContent: "Use metric units in reports.", path: "MEMORY.md",
      unifiedDiff: "- Use metric units.\n+ Use metric units in reports. Keep the source units in quotations." };
    const usage = { usedTokens: 82400, maxTokens: 200000, autoCompactThreshold: 167000,
      compactsAutomatically: true, cacheMissCause: "messages_changed" };
    try {
      await act(async () => root.render(<MemoryDreamReviewCard review={{ proposal, loading: false,
        resolving: false, error: null, resolve, reload: async () => {} }} />));
      expect(host.textContent).toContain(proposal.unifiedDiff);
      expect(host.textContent).toContain("Proposed memory");
      await page.screenshot({ element: host, path: "../../../.vitest/lane-d-memory-" + theme + ".png" });
      await act(async () => host.querySelector<HTMLButtonElement>("[data-memory-dream-review-approve]")!.click());
      expect(resolve).toHaveBeenCalledWith(true);
      host.style.cssText += ";padding:320px 24px 24px;display:flex;justify-content:flex-end";
      await act(async () => root.render(<ContextUsageRing usage={usage} />));
      expect(document.querySelector("[data-context-usage-popover]")).toBeNull();
      await act(async () => host.querySelector<HTMLButtonElement>("[data-context-usage-btn]")!.click());
      const panel = document.querySelector<HTMLElement>("[data-context-usage-popover]")!;
      expect(panel.textContent).toContain("83.5%");
      expect(panel.textContent).toContain("Messages changed");
      await page.screenshot({ element: panel, path: "../../../.vitest/lane-d-context-" + theme + ".png" });
    } finally {
      act(() => root.unmount());
      host.remove();
      document.documentElement.classList.remove("dark");
      document.documentElement.style.colorScheme = "";
      setWebLocaleForTest(null);
    }
  });
}
