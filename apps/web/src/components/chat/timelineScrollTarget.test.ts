// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { observeTimelineLayout } from "./timelineScrollTarget";

describe("observeTimelineLayout", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    document.body.innerHTML = "";
  });

  it("shares a single MutationObserver across callers, filters non-layout attributes, and disconnects cleanly", async () => {
    const observedCalls: Array<{ target: Node; options: MutationObserverInit | undefined }> = [];
    let constructed = 0;
    let disconnected = 0;
    const NativeMutationObserver = globalThis.MutationObserver;
    class TrackingMutationObserver extends NativeMutationObserver {
      constructor(callback: MutationCallback) {
        super(callback);
        constructed += 1;
      }
      override observe(target: Node, options?: MutationObserverInit) {
        observedCalls.push({ target, options });
        return super.observe(target, options);
      }
      override disconnect() {
        disconnected += 1;
        return super.disconnect();
      }
    }
    vi.stubGlobal("MutationObserver", TrackingMutationObserver);

    const scrollNode = document.createElement("div");
    const content = document.createElement("div");
    const row = document.createElement("div");
    content.append(row);
    scrollNode.append(content);
    document.body.append(scrollNode);

    const sampleA = vi.fn();
    const sampleB = vi.fn();
    const stopA = observeTimelineLayout(scrollNode, sampleA);
    const stopB = observeTimelineLayout(scrollNode, sampleB);

    // Two callers share one observer targeting `scrollNode` with layout-only attributeFilter.
    expect(constructed).toBe(1);
    expect(observedCalls).toHaveLength(1);
    expect(observedCalls[0]?.target).toBe(scrollNode);
    expect(observedCalls[0]?.options?.attributeFilter).toEqual(["style", "class", "hidden", "open"]);

    // Non-layout metadata flips on scrollNode or rows must NOT fire layout sampling.
    scrollNode.dataset.timelineScrolling = "true";
    row.dataset.goatRevealSettled = "true";
    row.dataset.rowLaidOut = "true";
    row.setAttribute("aria-expanded", "true");
    await Promise.resolve();
    expect(sampleA).not.toHaveBeenCalled();
    expect(sampleB).not.toHaveBeenCalled();

    // Layout-affecting style mutations still fire both subscribers synchronously via microtask.
    content.style.height = "120px";
    await Promise.resolve();
    expect(sampleA).toHaveBeenCalledTimes(1);
    expect(sampleB).toHaveBeenCalledTimes(1);

    // Replacing firstElementChild still observes mutations on the new content element.
    const nextContent = document.createElement("div");
    content.replaceWith(nextContent);
    await Promise.resolve();
    expect(sampleA).toHaveBeenCalledTimes(2);
    expect(sampleB).toHaveBeenCalledTimes(2);
    nextContent.style.height = "60px";
    await Promise.resolve();
    expect(sampleA).toHaveBeenCalledTimes(3);
    expect(sampleB).toHaveBeenCalledTimes(3);

    // Disconnecting one caller keeps the shared observer active for the other.
    stopA();
    expect(disconnected).toBe(0);
    nextContent.style.height = "80px";
    await Promise.resolve();
    expect(sampleA).toHaveBeenCalledTimes(3);
    expect(sampleB).toHaveBeenCalledTimes(4);

    // Disconnecting the last caller tears down the shared observer.
    stopB();
    expect(disconnected).toBe(1);
  });
});
