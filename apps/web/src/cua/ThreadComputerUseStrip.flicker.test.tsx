// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { hasActiveComputerUseStrip, ThreadComputerUseStrip } from "./ThreadComputerUseStrip.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
it("keeps normal cursor phases unmounted and shows intervention states", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  const common = { onStopComputerUse: vi.fn(), onResumeComputerUse: vi.fn(), locale: "en" as const };
  try {
    for (const cursorPhase of ["resting", "acting", "moving", "thinking", "resting"] as const) {
      await act(async () => root.render(<ThreadComputerUseStrip {...common} emergencyStopped={false} cursorPhase={cursorPhase} />));
      expect(container.querySelector("[data-cua-thread-strip]")).toBeNull();
      expect(hasActiveComputerUseStrip({ emergencyStopped: false, cursorPhase })).toBe(false);
    }
    for (const [expected, props] of [["stopped", { emergencyStopped: true }], ["permission_needed", { emergencyStopped: false, dockState: "permission_needed" as const }], ["waiting_for_you", { emergencyStopped: false, dockState: "approval" as const }], ["screen_locked", { emergencyStopped: false, cursorPhase: "screen_locked" as const }]] as const) {
      await act(async () => root.render(<ThreadComputerUseStrip {...common} {...props} />));
      expect(container.querySelector(`[data-cua-thread-strip="${expected}"]`)).not.toBeNull();
    }
  } finally { await act(async () => root.unmount()); }
});
