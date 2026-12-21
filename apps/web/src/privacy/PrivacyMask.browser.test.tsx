// Real Chromium browser test proving non-destructive CSS Custom Highlight (`CSS.highlights`) Privacy Masking:
// registers ::highlight(goat-privacy-mask) ranges across light DOM and open shadow DOM without mutating
// DOM text nodes or breaking text selection / copy.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import "../app.css";
import "../index.css";
import { V1Boundary } from "../V1Boundary.tsx";
import { V1I18n } from "../i18n.tsx";
import { PrivacyMaskQuickToggle } from "./PrivacyMaskQuickToggle.tsx";
import {
  isCssHighlightSupported,
  mountPrivacyMask,
  PRIVACY_MASK_HIGHLIGHT_NAME,
} from "./privacyMaskController.ts";
import { setPrivacyMaskEnabled } from "./privacyMaskStore.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setPrivacyMaskEnabled(false);
  window.localStorage.clear();
  document.body.innerHTML = "";
  delete document.documentElement.dataset.privacyMask;
  if (isCssHighlightSupported()) {
    CSS.highlights.delete(PRIVACY_MASK_HIGHLIGHT_NAME);
  }
});

describe("PrivacyMask CSS.highlights (Chromium browser)", () => {
  it("highlights sensitive spans across light + open shadow DOM without mutating textContent or breaking selection", async () => {
    expect(isCssHighlightSupported()).toBe(true);

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const stopController = mountPrivacyMask(host);

    const sampleLine =
      "User alice@example.com ran /Users/alice/repo with sk-proj-1234567890abcdef9876 on 10.42.8.15";

    act(() => {
      root.render(
        <V1I18n>
          <V1Boundary>
            <div>
              <PrivacyMaskQuickToggle />
              <p data-testid="transcript-line">{sampleLine}</p>
              <div data-testid="shadow-host" />
            </div>
          </V1Boundary>
        </V1I18n>,
      );
    });

    // Attach an open shadow root mimicking @pierre/diffs <diffs-container>.
    const shadowHost = host.querySelector<HTMLElement>("[data-testid='shadow-host']")!;
    const shadow = shadowHost.attachShadow({ mode: "open" });
    const shadowPre = document.createElement("pre");
    shadowPre.textContent = "export SECRET_HOST=db.internal";
    shadow.appendChild(shadowPre);

    cleanup = () => {
      stopController();
      act(() => root.unmount());
      host.remove();
    };

    // Initially OFF: no highlight registered.
    expect(CSS.highlights.has(PRIVACY_MASK_HIGHLIGHT_NAME)).toBe(false);

    // Click the Recessed Precision quick toggle button.
    const toggleBtn = host.querySelector<HTMLButtonElement>("[data-privacy-mask-toggle='true']")!;
    expect(toggleBtn.getAttribute("aria-pressed")).toBe("false");
    act(() => {
      toggleBtn.click();
    });
    expect(toggleBtn.getAttribute("aria-pressed")).toBe("true");
    expect(document.documentElement.dataset.privacyMask).toBe("true");

    // Wait for async scanner chunk + highlight registration.
    await expect.poll(() => CSS.highlights.get(PRIVACY_MASK_HIGHLIGHT_NAME)?.size ?? 0).toBeGreaterThanOrEqual(5);

    // Shadow root received its scoped highlight style.
    expect(shadow.querySelector("style[data-goat-privacy-mask-shadow='true']")).not.toBeNull();

    // DOM text nodes are completely unmutated!
    const paragraph = host.querySelector<HTMLParagraphElement>("[data-testid='transcript-line']")!;
    expect(paragraph.textContent).toBe(sampleLine);
    expect(shadowPre.textContent).toBe("export SECRET_HOST=db.internal");

    // Selection & copy text across masked ranges remain 100% intact.
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    const selRange = document.createRange();
    selRange.selectNodeContents(paragraph);
    selection.addRange(selRange);
    expect(selection.toString()).toBe(sampleLine);
    selection.removeAllRanges();

    // Toggling OFF clears CSS.highlights, removes data-privacy-mask, and cleans up shadow styles.
    act(() => {
      toggleBtn.click();
    });
    expect(toggleBtn.getAttribute("aria-pressed")).toBe("false");
    expect(document.documentElement.dataset.privacyMask).toBeUndefined();
    expect(CSS.highlights.has(PRIVACY_MASK_HIGHLIGHT_NAME)).toBe(false);
    expect(shadow.querySelector("style[data-goat-privacy-mask-shadow='true']")).toBeNull();
  });
});
