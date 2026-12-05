// @vitest-environment jsdom
// P1-04.3 item 3 (GOAT 1 #3992): once the workspace mounts after an update, the desktop may drop its awaiting-workspace
// install record. A window that stays blank never mounts this, so the record stays for diagnosis.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ConfirmUpdateWorkspace, resetConfirmUpdateWorkspaceForTests } from "./ConfirmUpdateWorkspace.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function mount() {
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(createElement(ConfirmUpdateWorkspace)));
  return () => act(() => root.unmount());
}

afterEach(() => {
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  resetConfirmUpdateWorkspaceForTests();
});

describe("ConfirmUpdateWorkspace", () => {
  it("tells the desktop once per page load that the workspace mounted", () => {
    const confirmUpdateWorkspace = vi.fn(async () => true);
    (window as { goat2Desktop?: unknown }).goat2Desktop = { confirmUpdateWorkspace };
    const unmountFirst = mount();
    unmountFirst();
    const unmountSecond = mount();
    unmountSecond();
    expect(confirmUpdateWorkspace).toHaveBeenCalledTimes(1);
  });

  it("does nothing outside the desktop app or on an older desktop", () => {
    expect(() => mount()()).not.toThrow();
    (window as { goat2Desktop?: unknown }).goat2Desktop = {};
    expect(() => mount()()).not.toThrow();
  });

  it("swallows a refused acknowledgement", async () => {
    const confirmUpdateWorkspace = vi.fn(async () => {
      throw new Error("Untrusted IPC sender.");
    });
    (window as { goat2Desktop?: unknown }).goat2Desktop = { confirmUpdateWorkspace };
    mount()();
    await Promise.resolve();
    expect(confirmUpdateWorkspace).toHaveBeenCalledTimes(1);
  });
});
