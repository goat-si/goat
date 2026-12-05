// @vitest-environment jsdom
// GOAT 2 web i18n runtime (src/i18n/index.ts): a language's catalog loads the first time it is chosen, the UI shows
// English until then and re-renders once it lands; a failed load retries on its own (1 s, 5 s, 30 s), then waits for
// the next language change (light check c7c400dc64b P2/P3).
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import de from "./translations/de.json";
import ko from "./translations/ko.json";
import {
  getWebLocale,
  resetWebCatalogsForTest,
  setWebLocaleLoaderForTest,
  t,
  useWebT,
} from "./index.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function Label() {
  const tr = useWebT();
  return createElement("span", null, tr("nav.inbox"));
}

function mountLabel() {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => root.render(createElement(Label)));
  return { container, unmount: () => act(() => root.unmount()) };
}

async function settle() {
  await act(async () => {
    for (let i = 0; i < 5; i++) await Promise.resolve();
  });
}

beforeEach(() => {
  resetWebCatalogsForTest();
  document.documentElement.lang = "en";
});

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  setWebLocaleLoaderForTest("ko", null);
  setWebLocaleLoaderForTest("de", null);
  document.documentElement.lang = "en";
  document.body.innerHTML = "";
});

describe("GOAT 2 web catalogs load on first use", () => {
  it("shows English until the chosen catalog loads, then re-renders in that language (cold ko)", async () => {
    let release: (() => void) | null = null;
    setWebLocaleLoaderForTest("ko", () => new Promise((resolve) => { release = () => resolve({ default: ko }); }));
    const view = mountLabel();
    expect(view.container.textContent).toBe("Inbox");

    await act(async () => {
      document.documentElement.lang = "ko";
      await Promise.resolve();
    });
    expect(getWebLocale()).toBe("en");
    expect(view.container.textContent).toBe("Inbox");
    expect(release).not.toBeNull();

    await act(async () => {
      release?.();
      await Promise.resolve();
    });
    await settle();
    expect(getWebLocale()).toBe("ko");
    expect(view.container.textContent).toBe(ko["nav.inbox"]);
    view.unmount();
  });

  it("retries a failed load on its own and re-renders when it lands", async () => {
    vi.useFakeTimers();
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    let calls = 0;
    setWebLocaleLoaderForTest("de", () => {
      calls += 1;
      return calls === 1 ? Promise.reject(new Error("chunk missing")) : Promise.resolve({ default: de });
    });
    const view = mountLabel();
    await act(async () => {
      document.documentElement.lang = "de";
      await Promise.resolve();
    });
    await settle();
    expect(calls).toBe(1);
    expect(error).toHaveBeenCalledTimes(1);
    expect(view.container.textContent).toBe("Inbox");
    // Renders and t() calls while the retry waits start no load of their own (light check d00f50e044e P3).
    for (let i = 0; i < 5; i++) {
      expect(getWebLocale()).toBe("en");
      expect(t("nav.inbox", undefined, "de")).toBe("Inbox");
    }
    await settle();
    expect(calls).toBe(1);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });
    await settle();
    expect(calls).toBe(2);
    expect(view.container.textContent).toBe(de["nav.inbox"]);
    view.unmount();
  });

  it("stops after the last retry and tries again only when the language is chosen again", async () => {
    vi.useFakeTimers();
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    let calls = 0;
    setWebLocaleLoaderForTest("de", () => {
      calls += 1;
      return Promise.reject(new Error("chunk missing"));
    });
    const view = mountLabel();
    await act(async () => {
      document.documentElement.lang = "de";
      await Promise.resolve();
    });
    await settle();
    for (const delay of [1_000, 5_000, 30_000]) {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(delay);
      });
      await settle();
    }
    expect(calls).toBe(4);
    expect(error).toHaveBeenCalledTimes(4);

    // Renders and t() calls do not hammer a broken chunk.
    expect(t("nav.inbox", undefined, "de")).toBe("Inbox");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    await settle();
    expect(calls).toBe(4);
    expect(view.container.textContent).toBe("Inbox");

    // Choosing the language again is a new request.
    setWebLocaleLoaderForTest("de", () => {
      calls += 1;
      return Promise.resolve({ default: de });
    });
    await act(async () => {
      document.documentElement.lang = "en";
      await Promise.resolve();
    });
    await act(async () => {
      document.documentElement.lang = "de";
      await Promise.resolve();
    });
    await settle();
    expect(calls).toBe(5);
    expect(view.container.textContent).toBe(de["nav.inbox"]);
    view.unmount();
  });
});
