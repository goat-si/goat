// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ContinueOnMachineDialog } from "./ContinueOnMachineDialog.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let cleanup: (() => void) | null = null;

async function mount(node: React.ReactElement) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

describe("ContinueOnMachineDialog", () => {
  it("transfers worktree pack to selected online peer machine and reports completion", async () => {
    setWebLocaleForTest("en");
    const onTransfer = vi.fn(async () => {});
    const onClose = vi.fn();

    const host = await mount(
      createElement(ContinueOnMachineDialog, {
        machines: [
          { nodeId: "mac-studio", name: "Mac Studio", online: true },
          { nodeId: "offline-box", name: "Offline Box", online: false },
        ],
        onTransfer,
        onClose,
      }),
    );

    const options = [...host.querySelectorAll("option")].map((o) => o.value);
    expect(options).toEqual(["mac-studio"]);

    await act(async () => host.querySelector<HTMLButtonElement>('[data-continue-start-btn]')?.click());
    expect(onTransfer).toHaveBeenCalledWith("mac-studio");
    expect(host.querySelector('[data-continue-done]')?.textContent).toContain("Mac Studio");
  });
});
