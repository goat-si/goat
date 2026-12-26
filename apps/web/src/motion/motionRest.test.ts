// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { readMotionRest, subscribeMotionRest, windowInUse } from "./motionRest.ts";

describe("motionRest hidden-page and webview guards (P0-6)", () => {
  afterEach(() => {
    document.documentElement.removeAttribute("data-motion-rest");
    document.body.replaceChildren();
    vi.restoreAllMocks();
  });

  it("treats a hidden document as not in use and away even when a webview is activeElement", () => {
    const guest = document.createElement("webview");
    guest.tabIndex = 0;
    document.body.append(guest);
    guest.focus();
    expect(document.activeElement).toBe(guest);

    vi.spyOn(document, "hasFocus").mockReturnValue(false);
    vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");

    expect(windowInUse(document)).toBe(false);
    expect(readMotionRest()).toBe("away");
  });

  it("notifies subscribers on document visibilitychange", () => {
    const listener = vi.fn();
    const unsub = subscribeMotionRest(listener);
    try {
      document.dispatchEvent(new Event("visibilitychange"));
      expect(listener).toHaveBeenCalledTimes(1);
    } finally {
      unsub();
    }
  });
});
