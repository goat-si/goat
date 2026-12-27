// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { behindDialog, watchDialogs } from "./openDialog.ts";

describe("openDialog MutationObserver filtering & rAF coalescing (P1)", () => {
  afterEach(() => {
    document.body.replaceChildren();
    vi.restoreAllMocks();
  });

  it("ignores <details open> and leaf streaming spans without querying the document, and coalesces dialog updates in rAF", async () => {
    const queued: FrameRequestCallback[] = [];
    vi.spyOn(globalThis, "requestAnimationFrame").mockImplementation((cb) => {
      queued.push(cb);
      return queued.length;
    });
    const listener = vi.fn();
    watchDialogs(listener);

    const querySpy = vi.spyOn(document, "querySelectorAll");
    querySpy.mockClear();

    // Streamed leaf spans and <details open> must not trigger document.querySelectorAll(DIALOG).
    const container = document.createElement("div");
    const details = document.createElement("details");
    document.body.append(container, details);
    await Promise.resolve();
    querySpy.mockClear();
    queued.length = 0;

    for (let i = 0; i < 20; i += 1) {
      const span = document.createElement("span");
      span.textContent = `word-${i}`;
      container.append(span);
    }
    details.setAttribute("open", "");
    await Promise.resolve();

    expect(querySpy).not.toHaveBeenCalled();
    expect(queued).toHaveLength(0);

    // Now mount an actual fixed modal dialog: should coalesce into one rAF and notify listener.
    const dialog = document.createElement("div");
    dialog.setAttribute("aria-modal", "true");
    dialog.style.position = "fixed";
    document.body.append(dialog);
    await Promise.resolve();

    expect(queued).toHaveLength(1);
    queued.shift()?.(16);
    expect(behindDialog(container)).toBe(true);
    expect(behindDialog(dialog)).toBe(false);
  });
});
