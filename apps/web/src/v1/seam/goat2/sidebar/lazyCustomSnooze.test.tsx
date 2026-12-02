// @vitest-environment jsdom
import { StrictMode, act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { V1I18n } from "../i18n.tsx";
import { setGoat2Navigator } from "../../npm/tanstack-react-router.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let mountedRoot: Root | null = null;
let mountedContainer: HTMLDivElement | null = null;

function unmountHost() {
  if (mountedRoot) {
    act(() => {
      mountedRoot?.unmount();
    });
    mountedRoot = null;
  }
  mountedContainer?.remove();
  mountedContainer = null;
}

async function waitForCondition(predicate: () => boolean, timeoutMs = 10_000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!predicate()) {
    if (Date.now() > deadline) {
      throw new Error("Timed out waiting for condition");
    }
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10));
    });
  }
}

beforeEach(() => {
  vi.resetModules();
  setGoat2Navigator(() => {});
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof Element.prototype.getAnimations !== "function") {
    Element.prototype.getAnimations = () => [];
  }
});

afterEach(() => {
  unmountHost();
  setGoat2Navigator(() => {});
  document.body.innerHTML = "";
});

describe("lazyCustomSnooze under React <StrictMode>", () => {
  it("opens CustomSnoozeDialog on the very first requestCustomSnooze() click without prematurely resolving null", async () => {
    const { CustomSnoozeDialogHost, requestCustomSnooze } = await import("./lazyCustomSnooze.tsx");

    mountedContainer = document.createElement("div");
    document.body.appendChild(mountedContainer);
    mountedRoot = createRoot(mountedContainer);

    act(() => {
      mountedRoot?.render(
        createElement(StrictMode, null, createElement(V1I18n, null, createElement(CustomSnoozeDialogHost))),
      );
    });

    let settled = false;
    let resolvedChoice: { readonly snoozedUntil: string } | null | undefined;
    let choicePromise: Promise<{ readonly snoozedUntil: string } | null> | null = null;

    await act(async () => {
      choicePromise = requestCustomSnooze();
      void choicePromise.then((choice) => {
        settled = true;
        resolvedChoice = choice;
      });
    });

    await waitForCondition(() => document.body.textContent?.includes("Custom snooze") ?? false);

    // Under <StrictMode>, mounting the lazy host must NOT cancel the live first request.
    expect(settled).toBe(false);
    expect(document.body.textContent).toContain("Custom snooze");

    const submitButton = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.type === "submit",
    );
    expect(submitButton).toBeDefined();

    await act(async () => {
      submitButton?.click();
      await Promise.resolve();
    });

    expect(settled).toBe(true);
    expect(resolvedChoice).toEqual({ snoozedUntil: expect.any(String) });
    expect(await choicePromise).toEqual(resolvedChoice);
  });

  it("handles subsequent requests and resolves null when Cancel is clicked under <StrictMode>", async () => {
    const { CustomSnoozeDialogHost, requestCustomSnooze } = await import("./lazyCustomSnooze.tsx");

    mountedContainer = document.createElement("div");
    document.body.appendChild(mountedContainer);
    mountedRoot = createRoot(mountedContainer);

    act(() => {
      mountedRoot?.render(
        createElement(StrictMode, null, createElement(V1I18n, null, createElement(CustomSnoozeDialogHost))),
      );
    });

    // First click -> Cancel
    let firstPromise: Promise<{ readonly snoozedUntil: string } | null> | null = null;
    await act(async () => {
      firstPromise = requestCustomSnooze();
    });
    await waitForCondition(() => document.body.textContent?.includes("Custom snooze") ?? false);

    const cancelButton1 = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Cancel",
    );
    expect(cancelButton1).toBeDefined();
    await act(async () => {
      cancelButton1?.click();
      await Promise.resolve();
    });
    expect(await firstPromise).toBeNull();

    // Second click -> dialog opens immediately and stays open until Cancel
    let secondSettled = false;
    let secondPromise: Promise<{ readonly snoozedUntil: string } | null> | null = null;
    await act(async () => {
      secondPromise = requestCustomSnooze();
      void secondPromise.then(() => {
        secondSettled = true;
      });
    });
    await waitForCondition(() => document.body.textContent?.includes("Custom snooze") ?? false);
    expect(secondSettled).toBe(false);
    expect(document.body.textContent).toContain("Custom snooze");

    const cancelButton2 = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Cancel",
    );
    await act(async () => {
      cancelButton2?.click();
      await Promise.resolve();
    });
    expect(await secondPromise).toBeNull();
  });

  it("resolves a pending request to null if CustomSnoozeDialogHost unmounts before resolution", async () => {
    const { CustomSnoozeDialogHost, requestCustomSnooze } = await import("./lazyCustomSnooze.tsx");

    mountedContainer = document.createElement("div");
    document.body.appendChild(mountedContainer);
    mountedRoot = createRoot(mountedContainer);

    act(() => {
      mountedRoot?.render(
        createElement(StrictMode, null, createElement(V1I18n, null, createElement(CustomSnoozeDialogHost))),
      );
    });

    let choicePromise: Promise<{ readonly snoozedUntil: string } | null> | null = null;
    await act(async () => {
      choicePromise = requestCustomSnooze();
      mountedRoot?.unmount();
      mountedRoot = null;
      await Promise.resolve();
    });

    expect(await choicePromise).toBeNull();
  });
});
